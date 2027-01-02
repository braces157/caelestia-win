//! Pure Caelestia concave-corner geometry generator.
//!
//! Generates exact C1 tangent circular-arc paths (`fillet_r = border.smoothing = 20dp`,
//! `inner_r = border.rounding = 25dp`, `panel_r = rounding.extraLarge = 28dp`) for the
//! outer monitor frame minus the inner desktop cutout, smoothly indented by any active
//! attached panels (bar popouts, dashboard, OSD/session/notifs). The bar can take any edge.

use crate::config::BarPosition;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point2 {
    pub x: f32,
    pub y: f32,
}

impl Point2 {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.right() && py >= self.y && py <= self.bottom()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PathCmd {
    BeginOuter(Point2),
    BeginCutout(Point2),
    LineTo(Point2),
    ArcTo { end: Point2, radius: f32, clockwise: bool },
    EndClosed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PanelProtrusion {
    /// Span along the host edge (e.g. top..bottom for left/right panels, left..right for top/bottom).
    pub span_start: f32,
    pub span_end: f32,
    /// Depth protruding inward from the inner border line (0.0 = closed).
    pub depth: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameGeometrySpec {
    pub width: f32,
    pub height: f32,
    /// edge the bar sits on, thin border will be on another three edges
    pub bar_side: BarPosition,
    pub bar_w: f32,
    pub border_t: f32,
    pub inner_r: f32,
    pub fillet_r: f32,
    pub panel_r: f32,
    pub top_panel: PanelProtrusion,
    pub left_panel: PanelProtrusion,
    pub right_panel: PanelProtrusion,
    pub bottom_panel: PanelProtrusion,
}

impl FrameGeometrySpec {
    pub fn inner_rect(&self) -> RectF {
        let inset = |side| if self.bar_side == side { self.bar_w } else { self.border_t };
        let (x, y) = (inset(BarPosition::Left), inset(BarPosition::Top));
        RectF::new(
            x,
            y,
            (self.width - x - inset(BarPosition::Right)).max(0.0),
            (self.height - y - inset(BarPosition::Bottom)).max(0.0),
        )
    }

    /// The panel that grows inward from `side`.
    pub fn panel_mut(&mut self, side: BarPosition) -> &mut PanelProtrusion {
        match side {
            BarPosition::Left => &mut self.left_panel,
            BarPosition::Right => &mut self.right_panel,
            BarPosition::Top => &mut self.top_panel,
            BarPosition::Bottom => &mut self.bottom_panel,
        }
    }

    /// Returns whether a pixel coordinate falls on the interactive shell surface
    /// (bar, borders, or any protruding open panel) vs the hollow desktop cutout.
    pub fn is_shell_hit(&self, px: f32, py: f32) -> bool {
        let ir = self.inner_rect();
        if !ir.contains(px, py) {
            return true;
        }
        if self.top_panel.depth > 1.0
            && px >= self.top_panel.span_start - self.fillet_r
            && px <= self.top_panel.span_end + self.fillet_r
            && py <= ir.y + self.top_panel.depth
        {
            return true;
        }
        if self.left_panel.depth > 1.0
            && py >= self.left_panel.span_start - self.fillet_r
            && py <= self.left_panel.span_end + self.fillet_r
            && px <= ir.x + self.left_panel.depth
        {
            return true;
        }
        if self.right_panel.depth > 1.0
            && py >= self.right_panel.span_start - self.fillet_r
            && py <= self.right_panel.span_end + self.fillet_r
            && px >= ir.right() - self.right_panel.depth
        {
            return true;
        }
        if self.bottom_panel.depth > 1.0
            && px >= self.bottom_panel.span_start - self.fillet_r
            && px <= self.bottom_panel.span_end + self.fillet_r
            && py >= ir.bottom() - self.bottom_panel.depth
        {
            return true;
        }
        false
    }
}

/// Outline of a panel joined to a bar, in a box of its own.
pub struct AttachedOutline {
    pub path: Vec<PathCmd>,
    /// How far the box starts before the panel along the bar.
    pub before: f32,
    /// How far it ends after the panel.
    pub after: f32,
    /// How far it reaches beyond the panel's outer edge.
    pub rise: f32,
}

/// Builds the outline of a panel that grows out of a flush bar on `side`.
/// `gaps` is the room from each end of `span` to the end of the screen. Where
/// there is room, the panel meets the bar in a concave corner. Without any, it
/// joins the screen edge too, and the concave corner moves to its outer side.
pub fn build_attached_path(side: BarPosition, span: f32, depth: f32, gaps: (f32, f32), fillet_r: f32, panel_r: f32) -> AttachedOutline {
    let fillet = fillet_r.min(depth * 0.5).max(0.0);
    let corner = panel_r.min(depth - fillet).min(span * 0.45).max(0.0);
    // Near the screen edge both corners give way, so docking there is gradual.
    let end = |gap: f32| {
        let room = (gap / fillet_r.max(1.0)).clamp(0.0, 1.0);
        (gap < 0.5, fillet.min(gap.max(0.0)), corner * room)
    };
    let ((start_docked, before, start_r), (end_docked, after, end_r)) = (end(gaps.0), end(gaps.1));
    // Along a short panel this corner and the one at the other end share the room.
    let dock = fillet.min(span * 0.5);
    let rise = if start_docked || end_docked { dock } else { 0.0 };
    let (near, far, len) = (before, before + span, before + span + after);
    let deep = depth + rise;
    // (along the bar, away from it) to box coordinates.
    let at = |along: f32, out: f32| match side {
        BarPosition::Top => Point2::new(along, out),
        BarPosition::Bottom => Point2::new(along, deep - out),
        BarPosition::Left => Point2::new(out, along),
        BarPosition::Right => Point2::new(deep - out, along),
    };
    // Two of these mirror the outline, which reverses every arc.
    let mirrored = matches!(side, BarPosition::Bottom | BarPosition::Left);
    let arc = |end: Point2, radius: f32, clockwise: bool| PathCmd::ArcTo { end, radius, clockwise: clockwise != mirrored };
    let mut path = vec![PathCmd::BeginOuter(at(0.0, 0.0))];
    if start_docked {
        path.push(PathCmd::LineTo(at(0.0, deep)));
        path.push(arc(at(dock, depth), dock, true));
    } else {
        path.push(arc(at(near, before), before, true));
        path.push(PathCmd::LineTo(at(near, depth - start_r)));
        path.push(arc(at(near + start_r, depth), start_r, false));
    }
    if end_docked {
        path.push(PathCmd::LineTo(at(len - dock, depth)));
        path.push(arc(at(len, deep), dock, true));
        path.push(PathCmd::LineTo(at(len, 0.0)));
    } else {
        path.push(PathCmd::LineTo(at(far - end_r, depth)));
        path.push(arc(at(far, depth - end_r), end_r, false));
        path.push(PathCmd::LineTo(at(far, after)));
        path.push(arc(at(len, 0.0), after, true));
    }
    path.push(PathCmd::EndClosed);
    AttachedOutline { path, before, after, rise }
}

/// Builds the exact Caelestia frame + concave-fillet cutout vector commands
/// (uses `D2D1_FILL_MODE_ALTERNATE`: outer rect figure minus inner cutout figure).
pub fn build_frame_path(s: &FrameGeometrySpec) -> Vec<PathCmd> {
    let mut cmds = Vec::with_capacity(48);
    // Without smoothing a panel meets the border in a square corner.
    let fillet = |end: Point2, radius: f32| {
        if radius > 0.5 { PathCmd::ArcTo { end, radius, clockwise: true } } else { PathCmd::LineTo(end) }
    };

    // Figure 1: Full-monitor outer rectangle
    cmds.push(PathCmd::BeginOuter(Point2::new(0.0, 0.0)));
    cmds.push(PathCmd::LineTo(Point2::new(s.width, 0.0)));
    cmds.push(PathCmd::LineTo(Point2::new(s.width, s.height)));
    cmds.push(PathCmd::LineTo(Point2::new(0.0, s.height)));
    cmds.push(PathCmd::EndClosed);

    // Figure 2: Inner cutout (clockwise)
    let inner = s.inner_rect();
    let (x0, y0) = (inner.x, inner.y);
    let x1 = inner.right().max(x0 + 2.0);
    let y1 = inner.bottom().max(y0 + 2.0);
    let ir = s.inner_r.min((x1 - x0) * 0.45).min((y1 - y0) * 0.45).max(0.0);

    cmds.push(PathCmd::BeginCutout(Point2::new(x0 + ir, y0)));

    // --- TOP EDGE (left -> right): optional panel ---
    let td = s.top_panel;
    if td.depth > 1.5 && td.span_end > td.span_start + 8.0 {
        let dl = td.span_start.max(x0 + ir + 2.0);
        let dr = td.span_end.min(x1 - ir - 2.0);
        if dr > dl + 8.0 {
            let f = s.fillet_r.min(td.depth * 0.5).min(dl - x0 - ir).min(x1 - ir - dr).max(0.0);
            let pr = s.panel_r.min(td.depth - f).min((dr - dl) * 0.45).max(0.0);
            if pr > 0.5 {
                cmds.push(PathCmd::LineTo(Point2::new(dl - f, y0)));
                cmds.push(fillet(Point2::new(dl, y0 + f), f));
                cmds.push(PathCmd::LineTo(Point2::new(dl, y0 + td.depth - pr)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(dl + pr, y0 + td.depth), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(dr - pr, y0 + td.depth)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(dr, y0 + td.depth - pr), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(dr, y0 + f)));
                cmds.push(fillet(Point2::new(dr + f, y0), f));
            }
        }
    }

    // Top-right inner corner
    cmds.push(PathCmd::LineTo(Point2::new(x1 - ir, y0)));
    if ir > 0.5 {
        cmds.push(PathCmd::ArcTo { end: Point2::new(x1, y0 + ir), radius: ir, clockwise: true });
    }

    // --- RIGHT EDGE (top -> bottom): optional panel ---
    let rp = s.right_panel;
    if rp.depth > 1.5 && rp.span_end > rp.span_start + 8.0 {
        let rt = rp.span_start.max(y0 + ir + 2.0);
        let rb = rp.span_end.min(y1 - ir - 2.0);
        if rb > rt + 8.0 {
            let f = s.fillet_r.min(rp.depth * 0.5).min(rt - y0 - ir).min(y1 - ir - rb).max(0.0);
            let pr = s.panel_r.min(rp.depth - f).min((rb - rt) * 0.45).max(0.0);
            if pr > 0.5 {
                cmds.push(PathCmd::LineTo(Point2::new(x1, rt - f)));
                cmds.push(fillet(Point2::new(x1 - f, rt), f));
                cmds.push(PathCmd::LineTo(Point2::new(x1 - rp.depth + pr, rt)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(x1 - rp.depth, rt + pr), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(x1 - rp.depth, rb - pr)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(x1 - rp.depth + pr, rb), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(x1 - f, rb)));
                cmds.push(fillet(Point2::new(x1, rb + f), f));
            }
        }
    }

    // Bottom-right inner corner
    cmds.push(PathCmd::LineTo(Point2::new(x1, y1 - ir)));
    if ir > 0.5 {
        cmds.push(PathCmd::ArcTo { end: Point2::new(x1 - ir, y1), radius: ir, clockwise: true });
    }

    // --- BOTTOM EDGE (right -> left): optional panel ---
    let bl = s.bottom_panel;
    if bl.depth > 1.5 && bl.span_end > bl.span_start + 8.0 {
        let ll = bl.span_start.max(x0 + ir + 2.0);
        let lr = bl.span_end.min(x1 - ir - 2.0);
        if lr > ll + 8.0 {
            let f = s.fillet_r.min(bl.depth * 0.5).min(ll - x0 - ir).min(x1 - ir - lr).max(0.0);
            let pr = s.panel_r.min(bl.depth - f).min((lr - ll) * 0.45).max(0.0);
            if pr > 0.5 {
                cmds.push(PathCmd::LineTo(Point2::new(lr + f, y1)));
                cmds.push(fillet(Point2::new(lr, y1 - f), f));
                cmds.push(PathCmd::LineTo(Point2::new(lr, y1 - bl.depth + pr)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(lr - pr, y1 - bl.depth), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(ll + pr, y1 - bl.depth)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(ll, y1 - bl.depth + pr), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(ll, y1 - f)));
                cmds.push(fillet(Point2::new(ll - f, y1), f));
            }
        }
    }

    // Bottom-left inner corner
    cmds.push(PathCmd::LineTo(Point2::new(x0 + ir, y1)));
    if ir > 0.5 {
        cmds.push(PathCmd::ArcTo { end: Point2::new(x0, y1 - ir), radius: ir, clockwise: true });
    }

    // --- LEFT EDGE (bottom -> top): optional panel ---
    let lp = s.left_panel;
    if lp.depth > 1.5 && lp.span_end > lp.span_start + 8.0 {
        let pt_top = lp.span_start.max(y0 + ir + 2.0);
        let pt_bot = lp.span_end.min(y1 - ir - 2.0);
        if pt_bot > pt_top + 8.0 {
            let f = s.fillet_r.min(lp.depth * 0.5).min(pt_top - y0 - ir).min(y1 - ir - pt_bot).max(0.0);
            let pr = s.panel_r.min(lp.depth - f).min((pt_bot - pt_top) * 0.45).max(0.0);
            if pr > 0.5 {
                cmds.push(PathCmd::LineTo(Point2::new(x0, pt_bot + f)));
                cmds.push(fillet(Point2::new(x0 + f, pt_bot), f));
                cmds.push(PathCmd::LineTo(Point2::new(x0 + lp.depth - pr, pt_bot)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(x0 + lp.depth, pt_bot - pr), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(x0 + lp.depth, pt_top + pr)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(x0 + lp.depth - pr, pt_top), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(x0 + f, pt_top)));
                cmds.push(fillet(Point2::new(x0, pt_top - f), f));
            }
        }
    }

    // Top-left inner corner (closes seamlessly onto start point x0 + ir, y0)
    cmds.push(PathCmd::LineTo(Point2::new(x0, y0 + ir)));
    if ir > 0.5 {
        cmds.push(PathCmd::ArcTo { end: Point2::new(x0 + ir, y0), radius: ir, clockwise: true });
    }
    cmds.push(PathCmd::EndClosed);
    cmds
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concave_fillets_are_exact_90deg_tangent_quarter_arcs() {
        let spec = FrameGeometrySpec {
            width: 2880.0,
            height: 1800.0,
            bar_side: BarPosition::Left,
            bar_w: 105.0,
            border_t: 18.0,
            inner_r: 44.0,
            fillet_r: 35.0,
            panel_r: 49.0,
            top_panel: PanelProtrusion { span_start: 1000.0, span_end: 1900.0, depth: 360.0 },
            left_panel: PanelProtrusion { span_start: 700.0, span_end: 1100.0, depth: 520.0 },
            right_panel: PanelProtrusion { span_start: 600.0, span_end: 1200.0, depth: 180.0 },
            bottom_panel: PanelProtrusion::default(),
        };
        let cmds = build_frame_path(&spec);
        // Every ArcTo in our C1 90-degree fillet design must satisfy |dx| == |dy| == radius
        let mut cur = Point2::new(0.0, 0.0);
        let mut arc_count = 0;
        for cmd in &cmds {
            match *cmd {
                PathCmd::BeginOuter(p) | PathCmd::BeginCutout(p) | PathCmd::LineTo(p) => cur = p,
                PathCmd::ArcTo { end, radius, .. } => {
                    let dx = (end.x - cur.x).abs();
                    let dy = (end.y - cur.y).abs();
                    assert!((dx - radius).abs() < 1e-3, "arc dx={dx} != r={radius}");
                    assert!((dy - radius).abs() < 1e-3, "arc dy={dy} != r={radius}");
                    cur = end;
                    arc_count += 1;
                }
                PathCmd::EndClosed => {}
            }
        }
        // 4 inner corners + 4 arcs per active panel (top + left + right = 12) = 16 quarter-arcs
        assert_eq!(arc_count, 16);
    }

    #[test]
    fn attached_panels_meet_the_bar_and_screen_edges_on_every_side() {
        for side in [BarPosition::Top, BarPosition::Bottom, BarPosition::Left, BarPosition::Right] {
            for depth in [0.5, 12.0, 300.0] {
                for gaps in [(500.0, 500.0), (0.0, 500.0), (500.0, 0.0), (0.0, 0.0), (7.0, 500.0)] {
                    let o = build_attached_path(side, 200.0, depth, gaps, 20.0, 28.0);
                    let (len, deep) = (200.0 + o.before + o.after, depth + o.rise);
                    let (w, h) = if side.is_horizontal() { (len, deep) } else { (deep, len) };
                    let case = format!("{side:?} depth {depth} gaps {gaps:?}");
                    assert_eq!(o.rise > 0.0, gaps.0 == 0.0 || gaps.1 == 0.0, "{case}");
                    assert!(o.before <= gaps.0 && o.after <= gaps.1, "{case}: leaves the screen");
                    let (mut cur, mut on_bar) = (Point2::new(0.0, 0.0), 0);
                    for cmd in &o.path {
                        let (p, radius) = match *cmd {
                            PathCmd::BeginOuter(p) | PathCmd::LineTo(p) => (p, None),
                            PathCmd::ArcTo { end, radius, .. } => (end, Some(radius)),
                            _ => continue,
                        };
                        assert!(p.x >= -1e-3 && p.x <= w + 1e-3 && p.y >= -1e-3 && p.y <= h + 1e-3, "{case}: {p:?}");
                        if let Some(radius) = radius {
                            assert!(((p.x - cur.x).abs() - radius).abs() < 1e-3 && ((p.y - cur.y).abs() - radius).abs() < 1e-3, "{case}");
                        }
                        let out = match side {
                            BarPosition::Top => p.y,
                            BarPosition::Bottom => h - p.y,
                            BarPosition::Left => p.x,
                            BarPosition::Right => w - p.x,
                        };
                        on_bar += usize::from(out.abs() < 1e-3);
                        cur = p;
                    }
                    assert_eq!(on_bar, 2, "{case}: both ends of the base lie on the bar");
                }
            }
        }
        // By the bar the corner curves away from the panel, outside it curves around it.
        let free = build_attached_path(BarPosition::Bottom, 200.0, 300.0, (500.0, 500.0), 20.0, 28.0).path;
        assert!(matches!(free[1], PathCmd::ArcTo { clockwise: false, .. }));
        assert!(matches!(free[3], PathCmd::ArcTo { clockwise: true, .. }));
    }

    #[test]
    fn corners_of_a_short_attached_panel_do_not_cross() {
        for gaps in [(0.0, 500.0), (500.0, 0.0), (0.0, 0.0)] {
            let o = build_attached_path(BarPosition::Top, 78.0, 300.0, gaps, 48.0, 32.0);
            // The outer edge only ever goes on along the bar.
            let outer: Vec<f32> = o.path.iter().filter_map(|cmd| match *cmd {
                PathCmd::LineTo(p) | PathCmd::ArcTo { end: p, .. } if (p.y - 300.0).abs() < 1e-3 => Some(p.x),
                _ => None,
            }).collect();
            assert!(outer.len() >= 2 && outer.windows(2).all(|p| p[0] <= p[1] + 1e-3), "{gaps:?}: {outer:?}");
        }
    }

    #[test]
    fn hit_test_distinguishes_hollow_desktop_from_bar_and_panels() {
        let spec = FrameGeometrySpec {
            width: 1920.0,
            height: 1080.0,
            bar_side: BarPosition::Left,
            bar_w: 60.0,
            border_t: 10.0,
            inner_r: 25.0,
            fillet_r: 20.0,
            panel_r: 28.0,
            top_panel: PanelProtrusion { span_start: 650.0, span_end: 1300.0, depth: 260.0 },
            left_panel: PanelProtrusion::default(),
            right_panel: PanelProtrusion::default(),
            bottom_panel: PanelProtrusion::default(),
        };
        assert!(spec.is_shell_hit(30.0, 500.0));   // Left bar
        assert!(spec.is_shell_hit(960.0, 120.0));  // Open dashboard
        assert!(!spec.is_shell_hit(960.0, 600.0)); // Hollow desktop center
    }

    #[test]
    fn frame_follows_the_bar_to_every_edge() {
        let (w, h, bar, border) = (1920.0, 1080.0, 60.0, 10.0);
        for (side, inner) in [
            (BarPosition::Left, RectF::new(bar, border, w - bar - border, h - 2.0 * border)),
            (BarPosition::Right, RectF::new(border, border, w - bar - border, h - 2.0 * border)),
            (BarPosition::Top, RectF::new(border, bar, w - 2.0 * border, h - bar - border)),
            (BarPosition::Bottom, RectF::new(border, border, w - 2.0 * border, h - bar - border)),
        ] {
            let none = PanelProtrusion::default();
            let mut spec = FrameGeometrySpec {
                width: w, height: h, bar_side: side, bar_w: bar, border_t: border, inner_r: 25.0, fillet_r: 20.0, panel_r: 28.0,
                top_panel: none, left_panel: none, right_panel: none, bottom_panel: none,
            };
            assert_eq!(spec.inner_rect(), inner, "{side:?}");
            // A popout grows out of the bar and stays clear of the other edges.
            *spec.panel_mut(side) = PanelProtrusion { span_start: 400.0, span_end: 700.0, depth: 200.0 };
            let (mut cur, mut arcs, mut cutout, mut deepest) = (Point2::new(0.0, 0.0), 0, false, 0.0f32);
            for cmd in build_frame_path(&spec) {
                let p = match cmd {
                    PathCmd::BeginCutout(p) => { cutout = true; p }
                    PathCmd::BeginOuter(p) | PathCmd::LineTo(p) => p,
                    PathCmd::ArcTo { end, radius, .. } => {
                        assert!(((end.x - cur.x).abs() - radius).abs() < 1e-3 && ((end.y - cur.y).abs() - radius).abs() < 1e-3, "{side:?}");
                        arcs += 1;
                        end
                    }
                    PathCmd::EndClosed => continue,
                };
                if cutout {
                    assert!(inner.contains(p.x, p.y), "{side:?}: {p:?} leaves the cutout");
                    if let PathCmd::LineTo(q) | PathCmd::ArcTo { end: q, .. } = cmd {
                        let out = match side {
                            BarPosition::Left => q.x - inner.x,
                            BarPosition::Right => inner.right() - q.x,
                            BarPosition::Top => q.y - inner.y,
                            BarPosition::Bottom => inner.bottom() - q.y,
                        };
                        let along = if side.is_horizontal() { q.x } else { q.y };
                        if (400.0..=700.0).contains(&along) { deepest = deepest.max(out); }
                    }
                }
                cur = p;
            }
            // Four inner corners and four around the panel.
            assert_eq!(arcs, 8, "{side:?}");
            assert!((deepest - 200.0).abs() < 1e-3, "{side:?}: {deepest}");
        }
    }

    #[test]
    fn panels_keep_their_shape_without_smoothing() {
        for side in [BarPosition::Left, BarPosition::Right, BarPosition::Top, BarPosition::Bottom] {
            let none = PanelProtrusion::default();
            let mut spec = FrameGeometrySpec {
                width: 1920.0, height: 1080.0, bar_side: side, bar_w: 60.0, border_t: 10.0, inner_r: 25.0, fillet_r: 0.0, panel_r: 28.0,
                top_panel: none, left_panel: none, right_panel: none, bottom_panel: none,
            };
            *spec.panel_mut(side) = PanelProtrusion { span_start: 400.0, span_end: 700.0, depth: 200.0 };
            let (path, inner) = (build_frame_path(&spec), spec.inner_rect());
            let at = |along: f32, out: f32| match side {
                BarPosition::Left => Point2::new(inner.x + out, along),
                BarPosition::Right => Point2::new(inner.right() - out, along),
                BarPosition::Top => Point2::new(along, inner.y + out),
                BarPosition::Bottom => Point2::new(along, inner.bottom() - out),
            };
            // Square where it meets the bar, still round on the far side.
            for corner in [at(400.0, 0.0), at(700.0, 0.0)] {
                assert!(path.contains(&PathCmd::LineTo(corner)), "{side:?}: no corner at {corner:?}");
            }
            let round = |p: Point2| path.iter().any(|cmd| matches!(cmd, PathCmd::ArcTo { end, radius, .. } if *end == p && *radius == 28.0));
            assert!(round(at(428.0, 200.0)) || round(at(400.0, 172.0)), "{side:?}");
            // Four inner corners and two on the panel.
            assert_eq!(path.iter().filter(|cmd| matches!(cmd, PathCmd::ArcTo { .. })).count(), 6, "{side:?}");
        }
    }
}
