//! Shared transport for the overview tile and full player.
use super::*;
use caelestia_core::anim::{AnimCurve, TimedAnim, step_all};
use windows::Win32::Graphics::Direct2D::{
    Common::D2D1_GRADIENT_STOP, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_QUADRATIC_BEZIER_SEGMENT, ID2D1RenderTarget,
};

pub struct PlaybackMotion {
    pause: TimedAnim,
    hover: TimedAnim,
    press: TimedAnim,
}

impl PlaybackMotion {
    pub fn new(playing: bool) -> Self {
        Self {
            pause: TimedAnim::new(playing as u8 as f32, AnimCurve::Standard),
            hover: TimedAnim::new(0., AnimCurve::ExpressiveFastEffects),
            press: TimedAnim::new(0., AnimCurve::Standard),
        }
    }

    pub fn set_playing(&mut self, playing: bool) {
        self.pause.set_target(playing as u8 as f32, 0.22, AnimCurve::Standard);
    }

    pub fn pointer(&mut self, over: bool, down: bool) {
        self.hover.set_target(over as u8 as f32, 0.17, AnimCurve::ExpressiveFastEffects);
        if over && down {
            self.press.set_target(1., 0.085, AnimCurve::Standard);
        } else if self.press.to > 0. {
            // Even a click delivered between consecutive frames should be tactile.
            if self.press.value < 0.55 {
                self.press.snap(0.55);
            }
            self.press.set_target(0., 0.26, AnimCurve::ExpressiveFastSpatial);
        }
    }

    pub fn step(&mut self, dt: f32) -> bool {
        step_all([&mut self.pause, &mut self.hover, &mut self.press], dt)
    }

    pub fn active(&self) -> bool {
        self.pause.active || self.hover.active || self.press.active
    }
}

fn triangle(dc: &ID2D1DeviceContext, ink: &ID2D1SolidColorBrush, x: f32, y: f32, sx: f32, sy: f32) -> Result<()> {
    let pt = |a: f32, b: f32| Vector2::new(x + a * sx, y + b * sy);
    let path = unsafe { dc.GetFactory()?.CreatePathGeometry()? };
    let sink = unsafe { path.Open()? };
    let corner = |point1, point2| unsafe { sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1, point2 }) };
    unsafe {
        sink.BeginFigure(pt(-7., -8.), D2D1_FIGURE_BEGIN_FILLED);
        corner(pt(-7., -12.), pt(-3.6, -10.));
        sink.AddLine(pt(10., -2.1));
        corner(pt(13.6, 0.), pt(10., 2.1));
        sink.AddLine(pt(-3.6, 10.));
        corner(pt(-7., 12.), pt(-7., 8.));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        dc.FillGeometry(&path, ink, None);
    }
    Ok(())
}

pub(super) fn transport(
    dc: &ID2D1DeviceContext,
    p: &M3DarkPalette,
    motion: &PlaybackMotion,
    center: Vector2,
    scale: f32,
    compact: bool,
    hover: Option<usize>,
    hits: &mut Vec<PanelHitRegion>,
) -> Result<()> {
    let (x, y) = (center.X.round(), center.Y.round());
    let gap = if compact { 60. } else { 78. };
    let radius = if compact { 25. } else { 31. };
    let hot = motion.hover.value;
    let radius = radius * scale * (1. + 0.06 * hot - 0.115 * motion.press.value);
    let circle = |cx, rad| D2D1_ELLIPSE { point: Vector2::new(cx, y), radiusX: rad, radiusY: rad };
    let first = hits.len();
    for (index, action) in [PanelClickAction::MediaPrev, PanelClickAction::MediaPlayPause, PanelClickAction::MediaNext]
        .into_iter()
        .enumerate()
    {
        let side = index as f32 - 1.;
        let cx = x + side * gap * scale;
        let hit_size = scale
            * match (compact, index) {
                (true, 1) => 56.,
                (false, 1) => 68.,
                (true, _) => 44.,
                _ => 48.,
            };
        hits.push(PanelHitRegion {
            rect: RectF::new(cx - hit_size / 2., y - hit_size / 2., hit_size, hit_size),
            action,
        });
        if index == 1 {
            continue;
        }
        let hovered = hover == Some(first + index);
        let unit = scale * if compact { 0.73 } else { 0.87 };
        let ink = brush(dc, if hovered { p.primary } else { p.on_surface })?;
        if hovered {
            let wash = brush(dc, p.primary.with_alpha(0.12))?;
            unsafe { dc.FillEllipse(&circle(cx, hit_size * 0.45), &wash) };
        }
        triangle(dc, &ink, cx - side * 4.6 * unit, y, side * 0.90 * unit, unit)?;
        let bar = RectF::new(cx + (side * 10. - 1.85) * unit, y - 10.5 * unit, 3.7 * unit, 21. * unit);
        unsafe { dc.FillRoundedRectangle(&rrect(bar, 1.85 * unit), &ink) };
    }

    let stops = [
        D2D1_GRADIENT_STOP { position: 0., color: col(p.primary) },
        D2D1_GRADIENT_STOP { position: 0.45, color: col(p.primary) },
        D2D1_GRADIENT_STOP { position: 1., color: col(p.tertiary) },
    ];
    let edge = brush(dc, p.primary.with_alpha(0.10 + 0.12 * hot))?;
    let rim = brush(dc, p.primary.with_alpha(0.20 + 0.28 * hot))?;
    let outer = radius + scale * (3.5 + hot * 1.7);
    unsafe {
        let ramp = ID2D1RenderTarget::CreateGradientStopCollection(dc, &stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
        let fill = dc.CreateLinearGradientBrush(
            &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2::new(x - radius, y - radius),
                endPoint: Vector2::new(x + radius, y + radius),
            },
            None,
            &ramp,
        )?;
        dc.FillEllipse(&circle(x, outer), &edge);
        dc.DrawEllipse(&circle(x, outer), &rim, scale, None);
        dc.FillEllipse(&circle(x, radius), &fill);
    }

    // The glyph follows the actual media session, including changes from a keyboard.
    let t = motion.pause.value;
    let unit = radius / 25.;
    if t < 1. {
        let ink = brush(dc, p.on_primary.with_alpha(1. - t))?;
        let s = unit * (1. - 0.45 * t);
        triangle(dc, &ink, x, y, s, s)?;
    }
    if t > 0. {
        let ink = brush(dc, p.on_primary.with_alpha(t))?;
        let h = unit * (12. + 7. * t);
        for sign in [-1., 1.] {
            let rect = RectF::new(x + (sign * (2.5 + 2.2 * t) - 2.6) * unit, y - h / 2., 5.2 * unit, h);
            unsafe { dc.FillRoundedRectangle(&rrect(rect, 2.2 * unit), &ink) };
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fast_click_reverses_and_settles() {
        let mut motion = PlaybackMotion::new(false);
        motion.pointer(true, true);
        motion.pointer(true, false);
        assert!(motion.press.value > 0.);
        motion.set_playing(true);
        motion.step(0.07);
        motion.set_playing(false);
        motion.pointer(false, false);
        for _ in 0..80 {
            motion.step(1. / 144.);
        }
        assert!(!motion.active());
        assert_eq!((motion.pause.value, motion.hover.value, motion.press.value), (0., 0., 0.));
    }
}
