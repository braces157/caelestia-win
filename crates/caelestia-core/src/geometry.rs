//! Pure Caelestia concave-corner geometry generator.
//!
//! Generates exact C1 tangent circular-arc paths (`fillet_r = border.smoothing = 20dp`,
//! `inner_r = border.rounding = 25dp`, `panel_r = rounding.extraLarge = 28dp`) for the
//! outer monitor frame minus the inner desktop cutout, smoothly indented by any active
//! attached panels (left-bar popout, top-center dashboard, right-edge OSD/session/notifs).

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
    pub bar_w: f32,
    pub border_t: f32,
    pub inner_r: f32,
    pub fillet_r: f32,
    pub panel_r: f32,
    pub top_dashboard: PanelProtrusion,
    pub left_popout: PanelProtrusion,
    pub right_panel: PanelProtrusion,
    pub bottom_launcher: PanelProtrusion,
}

impl FrameGeometrySpec {
    pub fn inner_rect(&self) -> RectF {
        RectF::new(
            self.bar_w,
            self.border_t,
            (self.width - self.bar_w - self.border_t).max(0.0),
            (self.height - self.border_t * 2.0).max(0.0),
        )
    }

    /// Returns whether a pixel coordinate falls on the interactive shell surface
    /// (left bar, borders, or any protruding open panel) vs the hollow desktop cutout.
    pub fn is_shell_hit(&self, px: f32, py: f32) -> bool {
        let ir = self.inner_rect();
        if !ir.contains(px, py) {
            return true;
        }
        if self.top_dashboard.depth > 1.0
            && px >= self.top_dashboard.span_start - self.fillet_r
            && px <= self.top_dashboard.span_end + self.fillet_r
            && py <= ir.y + self.top_dashboard.depth
        {
            return true;
        }
        if self.left_popout.depth > 1.0
            && py >= self.left_popout.span_start - self.fillet_r
            && py <= self.left_popout.span_end + self.fillet_r
            && px <= ir.x + self.left_popout.depth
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
        if self.bottom_launcher.depth > 1.0
            && px >= self.bottom_launcher.span_start - self.fillet_r
            && px <= self.bottom_launcher.span_end + self.fillet_r
            && py >= ir.bottom() - self.bottom_launcher.depth
        {
            return true;
        }
        false
    }
}

/// Outline of a panel that grows out of a flush bar on `side`, and how far its
/// concave corners reach past each end of `span`. The box starts at the origin,
/// `span` plus both corners long and `depth` deep, and touches the bar with one
/// whole edge.
pub fn build_attached_path(side: BarPosition, span: f32, depth: f32, fillet_r: f32, panel_r: f32) -> (Vec<PathCmd>, f32) {
    let f = fillet_r.min(depth * 0.5).max(0.0);
    let pr = panel_r.min(depth - f).min(span * 0.45).max(0.0);
    let (near, far, len) = (f, f + span, span + 2.0 * f);
    // (along the bar, away from it) to panel coordinates.
    let at = |along: f32, out: f32| match side {
        BarPosition::Top => Point2::new(along, out),
        BarPosition::Bottom => Point2::new(along, depth - out),
        BarPosition::Left => Point2::new(out, along),
        BarPosition::Right => Point2::new(depth - out, along),
    };
    // Two of these mirror the outline, which reverses every arc.
    let mirrored = matches!(side, BarPosition::Bottom | BarPosition::Left);
    let arc = |end: Point2, radius: f32, clockwise: bool| PathCmd::ArcTo { end, radius, clockwise: clockwise != mirrored };
    let cmds = vec![
        PathCmd::BeginOuter(at(0.0, 0.0)),
        arc(at(near, f), f, true),
        PathCmd::LineTo(at(near, depth - pr)),
        arc(at(near + pr, depth), pr, false),
        PathCmd::LineTo(at(far - pr, depth)),
        arc(at(far, depth - pr), pr, false),
        PathCmd::LineTo(at(far, f)),
        arc(at(len, 0.0), f, true),
        PathCmd::EndClosed,
    ];
    (cmds, f)
}

/// Builds the exact Caelestia frame + concave-fillet cutout vector commands
/// (uses `D2D1_FILL_MODE_ALTERNATE`: outer rect figure minus inner cutout figure).
pub fn build_frame_path(s: &FrameGeometrySpec) -> Vec<PathCmd> {
    let mut cmds = Vec::with_capacity(48);

    // Figure 1: Full-monitor outer rectangle
    cmds.push(PathCmd::BeginOuter(Point2::new(0.0, 0.0)));
    cmds.push(PathCmd::LineTo(Point2::new(s.width, 0.0)));
    cmds.push(PathCmd::LineTo(Point2::new(s.width, s.height)));
    cmds.push(PathCmd::LineTo(Point2::new(0.0, s.height)));
    cmds.push(PathCmd::EndClosed);

    // Figure 2: Inner cutout (clockwise)
    let x0 = s.bar_w;
    let y0 = s.border_t;
    let x1 = (s.width - s.border_t).max(x0 + 2.0);
    let y1 = (s.height - s.border_t).max(y0 + 2.0);
    let ir = s.inner_r.min((x1 - x0) * 0.45).min((y1 - y0) * 0.45).max(0.0);

    cmds.push(PathCmd::BeginCutout(Point2::new(x0 + ir, y0)));

    // --- TOP EDGE (left -> right): optional top-center dashboard ---
    let td = s.top_dashboard;
    if td.depth > 1.5 && td.span_end > td.span_start + 8.0 {
        let dl = td.span_start.max(x0 + ir + 2.0);
        let dr = td.span_end.min(x1 - ir - 2.0);
        if dr > dl + 8.0 {
            let f = s.fillet_r.min(td.depth * 0.5).min(dl - x0 - ir).min(x1 - ir - dr).max(0.0);
            let pr = s.panel_r.min(td.depth - f).min((dr - dl) * 0.45).max(0.0);
            if f > 0.5 && pr > 0.5 {
                cmds.push(PathCmd::LineTo(Point2::new(dl - f, y0)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(dl, y0 + f), radius: f, clockwise: true });
                cmds.push(PathCmd::LineTo(Point2::new(dl, y0 + td.depth - pr)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(dl + pr, y0 + td.depth), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(dr - pr, y0 + td.depth)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(dr, y0 + td.depth - pr), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(dr, y0 + f)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(dr + f, y0), radius: f, clockwise: true });
            }
        }
    }

    // Top-right inner corner
    cmds.push(PathCmd::LineTo(Point2::new(x1 - ir, y0)));
    if ir > 0.5 {
        cmds.push(PathCmd::ArcTo { end: Point2::new(x1, y0 + ir), radius: ir, clockwise: true });
    }

    // --- RIGHT EDGE (top -> bottom): optional OSD / Session / Notifications drawer ---
    let rp = s.right_panel;
    if rp.depth > 1.5 && rp.span_end > rp.span_start + 8.0 {
        let rt = rp.span_start.max(y0 + ir + 2.0);
        let rb = rp.span_end.min(y1 - ir - 2.0);
        if rb > rt + 8.0 {
            let f = s.fillet_r.min(rp.depth * 0.5).min(rt - y0 - ir).min(y1 - ir - rb).max(0.0);
            let pr = s.panel_r.min(rp.depth - f).min((rb - rt) * 0.45).max(0.0);
            if f > 0.5 && pr > 0.5 {
                cmds.push(PathCmd::LineTo(Point2::new(x1, rt - f)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(x1 - f, rt), radius: f, clockwise: true });
                cmds.push(PathCmd::LineTo(Point2::new(x1 - rp.depth + pr, rt)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(x1 - rp.depth, rt + pr), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(x1 - rp.depth, rb - pr)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(x1 - rp.depth + pr, rb), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(x1 - f, rb)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(x1, rb + f), radius: f, clockwise: true });
            }
        }
    }

    // Bottom-right inner corner
    cmds.push(PathCmd::LineTo(Point2::new(x1, y1 - ir)));
    if ir > 0.5 {
        cmds.push(PathCmd::ArcTo { end: Point2::new(x1 - ir, y1), radius: ir, clockwise: true });
    }

    // --- BOTTOM EDGE (right -> left): optional bottom-center launcher ---
    let bl = s.bottom_launcher;
    if bl.depth > 1.5 && bl.span_end > bl.span_start + 8.0 {
        let ll = bl.span_start.max(x0 + ir + 2.0);
        let lr = bl.span_end.min(x1 - ir - 2.0);
        if lr > ll + 8.0 {
            let f = s.fillet_r.min(bl.depth * 0.5).min(ll - x0 - ir).min(x1 - ir - lr).max(0.0);
            let pr = s.panel_r.min(bl.depth - f).min((lr - ll) * 0.45).max(0.0);
            if f > 0.5 && pr > 0.5 {
                cmds.push(PathCmd::LineTo(Point2::new(lr + f, y1)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(lr, y1 - f), radius: f, clockwise: true });
                cmds.push(PathCmd::LineTo(Point2::new(lr, y1 - bl.depth + pr)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(lr - pr, y1 - bl.depth), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(ll + pr, y1 - bl.depth)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(ll, y1 - bl.depth + pr), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(ll, y1 - f)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(ll - f, y1), radius: f, clockwise: true });
            }
        }
    }

    // Bottom-left inner corner
    cmds.push(PathCmd::LineTo(Point2::new(x0 + ir, y1)));
    if ir > 0.5 {
        cmds.push(PathCmd::ArcTo { end: Point2::new(x0, y1 - ir), radius: ir, clockwise: true });
    }

    // --- LEFT EDGE (bottom -> top): optional left-bar concave popout ---
    let lp = s.left_popout;
    if lp.depth > 1.5 && lp.span_end > lp.span_start + 8.0 {
        let pt_top = lp.span_start.max(y0 + ir + 2.0);
        let pt_bot = lp.span_end.min(y1 - ir - 2.0);
        if pt_bot > pt_top + 8.0 {
            let f = s.fillet_r.min(lp.depth * 0.5).min(pt_top - y0 - ir).min(y1 - ir - pt_bot).max(0.0);
            let pr = s.panel_r.min(lp.depth - f).min((pt_bot - pt_top) * 0.45).max(0.0);
            if f > 0.5 && pr > 0.5 {
                cmds.push(PathCmd::LineTo(Point2::new(x0, pt_bot + f)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(x0 + f, pt_bot), radius: f, clockwise: true });
                cmds.push(PathCmd::LineTo(Point2::new(x0 + lp.depth - pr, pt_bot)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(x0 + lp.depth, pt_bot - pr), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(x0 + lp.depth, pt_top + pr)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(x0 + lp.depth - pr, pt_top), radius: pr, clockwise: false });
                cmds.push(PathCmd::LineTo(Point2::new(x0 + f, pt_top)));
                cmds.push(PathCmd::ArcTo { end: Point2::new(x0, pt_top - f), radius: f, clockwise: true });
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
            bar_w: 105.0,
            border_t: 18.0,
            inner_r: 44.0,
            fillet_r: 35.0,
            panel_r: 49.0,
            top_dashboard: PanelProtrusion { span_start: 1000.0, span_end: 1900.0, depth: 360.0 },
            left_popout: PanelProtrusion { span_start: 700.0, span_end: 1100.0, depth: 520.0 },
            right_panel: PanelProtrusion { span_start: 600.0, span_end: 1200.0, depth: 180.0 },
            bottom_launcher: PanelProtrusion::default(),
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
    fn attached_panels_meet_the_bar_with_a_full_edge_on_every_side() {
        for side in [BarPosition::Top, BarPosition::Bottom, BarPosition::Left, BarPosition::Right] {
            for depth in [0.5, 12.0, 300.0] {
                let (cmds, f) = build_attached_path(side, 200.0, depth, 20.0, 28.0);
                let len = 200.0 + 2.0 * f;
                let (w, h) = if side.is_horizontal() { (len, depth) } else { (depth, len) };
                let mut cur = Point2::new(0.0, 0.0);
                let mut on_bar = 0;
                for cmd in &cmds {
                    let (p, arc) = match *cmd {
                        PathCmd::BeginOuter(p) | PathCmd::LineTo(p) => (p, None),
                        PathCmd::ArcTo { end, radius, clockwise } => (end, Some((radius, clockwise))),
                        _ => continue,
                    };
                    assert!(p.x >= -1e-3 && p.x <= w + 1e-3 && p.y >= -1e-3 && p.y <= h + 1e-3, "{side:?} {p:?}");
                    if let Some((radius, _)) = arc {
                        assert!(((p.x - cur.x).abs() - radius).abs() < 1e-3 && ((p.y - cur.y).abs() - radius).abs() < 1e-3);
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
                assert_eq!(on_bar, 2, "{side:?}: both ends of the base lie on the bar");
            }
        }
        // The corner by the bar curves away from the panel, the outer one around it.
        let (cmds, _) = build_attached_path(BarPosition::Bottom, 200.0, 300.0, 20.0, 28.0);
        assert!(matches!(cmds[1], PathCmd::ArcTo { clockwise: false, .. }));
        assert!(matches!(cmds[3], PathCmd::ArcTo { clockwise: true, .. }));
    }

    #[test]
    fn hit_test_distinguishes_hollow_desktop_from_bar_and_panels() {
        let spec = FrameGeometrySpec {
            width: 1920.0,
            height: 1080.0,
            bar_w: 60.0,
            border_t: 10.0,
            inner_r: 25.0,
            fillet_r: 20.0,
            panel_r: 28.0,
            top_dashboard: PanelProtrusion { span_start: 650.0, span_end: 1300.0, depth: 260.0 },
            left_popout: PanelProtrusion::default(),
            right_panel: PanelProtrusion::default(),
            bottom_launcher: PanelProtrusion::default(),
        };
        assert!(spec.is_shell_hit(30.0, 500.0));   // Left bar
        assert!(spec.is_shell_hit(960.0, 120.0));  // Open dashboard
        assert!(!spec.is_shell_hit(960.0, 600.0)); // Hollow desktop center
    }
}
