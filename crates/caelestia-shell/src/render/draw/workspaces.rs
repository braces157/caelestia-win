//! One fixed slot per workspace. DWM moves the highlight over a second,
//! recoloured copy of the same icons without repainting on focus changes.
use super::*;

#[derive(PartialEq)]
pub struct WorkspaceInk {
    pub bounds: RectF,
    pub scale: f32,
    icons: Vec<Option<&'static str>>,
    icon_size: f32,
    inset: f32,
    fill: Rgba,
    ink: Rgba,
}

impl WorkspaceInk {
    pub(super) fn layout(
        monitor: Option<&GlazeMonitorState>, compact: bool, width: f32, scale: f32, palette: &M3DarkPalette,
    ) -> Self {
        let inset = (if compact { 5. } else { 6. }) * scale;
        let diameter = (width - 2. * inset).max(scale);
        let icon_size = (if compact { 14. } else { 18. }) * scale;
        // Use GlazeWM's first window consistently even while switching focus.
        let icons: Vec<_> = match monitor {
            Some(m) => m.workspaces.iter().map(|w| {
                w.window_processes.first().map(|process| app_category_icon(process))
            }).collect(),
            None => vec![None; 5],
        };
        let count = icons.len() as f32;
        let height = 2. * inset + count * diameter + (count - 1.) * 2. * scale;
        Self {
            bounds: RectF::new(0., 0., diameter, height),
            scale, icons, icon_size, inset, fill: palette.primary, ink: palette.on_primary,
        }
    }

    fn top(&self, index: usize) -> f32 {
        self.inset + index as f32 * (self.bounds.w + 2. * self.scale)
    }

    pub(super) fn place(&mut self, pill: RectF, active: usize, trail: &mut WorkspaceTrailAnim, enabled: bool) {
        self.bounds.x = pill.x + (pill.w - self.bounds.w) * 0.5;
        self.bounds.y = pill.y;
        let top = self.top(active);
        trail.set_bounds(top, top + self.bounds.w, enabled);
    }

    pub(super) fn slots(&self) -> impl Iterator<Item = RectF> + '_ {
        let r = self.bounds;
        (0..self.icons.len()).map(move |i| RectF::new(r.x, r.y + self.top(i), r.w, r.w))
    }

    pub(super) fn draw_base(
        &self, dc: &ID2D1DeviceContext, fonts: &FontEngine, palette: &M3DarkPalette, settled: Option<usize>,
    ) -> Result<()> {
        for (i, rect) in self.slots().enumerate() {
            let color = if settled == Some(i) {
                // Offscreen exports have no compositor, so draw the highlight here.
                let bg = brush(dc, self.fill)?;
                unsafe { dc.FillRoundedRectangle(&rrect(rect, rect.w * 0.5), &bg) };
                self.ink
            } else if self.icons[i].is_some() {
                palette.on_surface_variant
            } else {
                palette.outline_variant
            };
            self.draw_slot(dc, fonts, i, rect, color)?;
        }
        Ok(())
    }

    pub fn paint(&self, dc: &ID2D1DeviceContext, offset: POINT, fonts: &FontEngine) -> Result<()> {
        unsafe {
            dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            dc.Clear(Some(&col(self.fill)));
        }
        for (i, rect) in self.slots().enumerate() {
            self.draw_slot(dc, fonts, i, rect, self.ink)?;
        }
        Ok(())
    }

    fn draw_slot(&self, dc: &ID2D1DeviceContext, fonts: &FontEngine, i: usize, rect: RectF, color: Rgba) -> Result<()> {
        if let Some(icon) = self.icons[i] {
            return draw_text(
                dc, fonts, icon, FAMILY_ICONS, self.icon_size, FontEngine::weight_normal(),
                DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, rect, color, false,
            );
        }
        let center = Vector2::new(rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);
        let dot = D2D1_ELLIPSE { point: center, radiusX: rect.w / 8., radiusY: rect.w / 8. };
        let fg = brush(dc, color)?;
        unsafe { dc.FillEllipse(&dot, &fg) };
        Ok(())
    }
}

#[test]
fn extra_windows_do_not_add_icons_or_move_workspaces() {
    let mut monitor = GlazeMonitorState::default();
    monitor.workspaces = vec![Default::default(); 3];
    monitor.workspaces[0].window_processes = vec!["chrome".into()];
    monitor.workspaces[2].window_processes = vec!["T3 Code".into(), "Spotify".into(), "pwsh".into()];
    let palette = M3DarkPalette::caelestia_default();
    for scale in [1., 1.25, 1.75, 2.] {
        for (compact, width, diameter) in [(false, 40., 28.), (true, 30., 20.)] {
            let ink = WorkspaceInk::layout(Some(&monitor), compact, width * scale, scale, &palette);
            assert_eq!(ink.icons, [Some("web"), None, Some("code")]);
            let slots: Vec<_> = ink.slots().collect();
            assert!(slots.iter().all(|s| s.h == diameter * scale && s.w == s.h));
            assert_eq!(slots[2].y - slots[1].y, (diameter + 2.) * scale);
            assert_eq!(slots[2].bottom() + ink.inset, ink.bounds.h);
        }
    }
}
