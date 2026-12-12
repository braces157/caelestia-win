//! All tabs share a fixed viewport. Only the pages and underline animate.
use caelestia_core::anim::{AnimCurve, TimedAnim};

const WIDTH: f32 = 870.;
const HEIGHT: f32 = 510.;

#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub indicator: f32,
    pub left: [Option<f32>; 4],
}

#[derive(Clone)]
pub struct Dashboard {
    pub(super) page_snapshot: bool,
    pub scale: f32,
    size: (f32, f32),
    start: Frame,
    selected: u8,
    progress: TimedAnim,
}

impl Dashboard {
    pub fn new(width: f32, height: f32, dpi: f32, available_width: f32) -> Self {
        // Resolve the overview footprint once per monitor, including a fit
        // limit for narrow displays where full-size controls would overflow.
        let scale = dpi.min(available_width / (WIDTH * 0.86)).min(height * 0.62 / (HEIGHT * 0.95));
        let sx = (width / 1920.).clamp(scale * 0.86, scale);
        let sy = (height / 1080.).clamp(scale * 0.95, scale);
        let size = ((WIDTH * sx).round(), (HEIGHT * sy).round());
        let progress = TimedAnim::new(1., AnimCurve::Standard);
        Self { page_snapshot: false, scale, size, start: Frame { indicator: 0., left: [Some(0.), None, None, None] }, selected: 0, progress }
    }

    /// Paint a stationary page once. During the slide the compositor owns
    /// its translation and the independently moving tab underline.
    pub fn snapshot(&self, page: u8) -> Self {
        let mut view = self.clone();
        view.selected = page;
        view.progress.snap(1.);
        view.page_snapshot = true;
        view
    }

    pub fn underline(&self) -> caelestia_core::geometry::RectF {
        let pos = self.frame().indicator.clamp(0., 3.);
        let widths = [82., 48., 96., 68.];
        let a = widths[pos.floor() as usize];
        let b = widths[pos.ceil() as usize];
        let width = self.scale * (a + (b - a) * pos.fract());
        let pad = 14. * self.scale;
        let tab_width = (self.size.0 - 2. * pad) * 0.25;
        let x = pad + (pos + 0.5) * tab_width - width * 0.5;
        caelestia_core::geometry::RectF::new(x, 63. * self.scale, width, 3. * self.scale)
    }

    pub fn tab(&self) -> u8 {
        self.selected
    }
    pub fn size(&self) -> (f32, f32) {
        self.size
    }

    /// Overview columns shared by drawing and damage tracking.
    pub fn overview_widths(&self) -> (f32, f32) {
        let inner = self.size.0 - 2. * (14. * self.scale);
        let media = (200. * self.scale).min(inner * 0.27);
        ((inner - media - 12. * self.scale).max(360. * self.scale), media)
    }

    /// For an animation-only frame, start in the gap before the moving cards.
    /// A tab slide can move every pixel, including the last settling frame
    /// (which the caller marks as a full repaint).
    pub fn overview_update_left(&self, gauges: bool) -> i32 {
        if self.selected != 0 || self.active() {
            return 0;
        }
        let (left, _) = self.overview_widths();
        let x = 14. * self.scale + left;
        let edge = if gauges { x - 106. * self.scale } else { x + 12. * self.scale };
        (edge - 6. * self.scale).floor().max(0.) as i32
    }
    pub fn active(&self) -> bool {
        self.progress.active
    }
    pub fn step(&mut self, dt: f32) -> bool {
        self.progress.step(dt)
    }

    pub fn select(&mut self, tab: u8) {
        if tab == self.selected || tab >= 4 {
            return;
        }
        let mut start = self.frame();
        // Reverse a visible slide in place. A new destination enters just
        // outside the current viewport, even when several tabs were skipped.
        if start.left[tab as usize].is_none() {
            // Keep partially visible pages side by side on a third quick click.
            // Their far edges may already be outside the current viewport.
            let width = self.size.0;
            let visible = start.left.iter().flatten().copied();
            let edge = if tab > self.selected {
                visible.fold(0., f32::max) + width
            } else {
                visible.fold(0., f32::min) - width
            };
            start.left[tab as usize] = Some(edge);
        }
        self.start = start;
        self.selected = tab;
        self.progress.snap(0.);
        self.progress.set_target(1., 0.36, AnimCurve::Standard);
    }

    pub fn frame(&self) -> Frame {
        let width = self.size.0;
        let t = self.progress.value;
        let mut left = [None; 4];
        if t >= 1. {
            left[self.selected as usize] = Some(0.);
            return Frame { indicator: self.selected as f32, left };
        }
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let travel = self.start.left[self.selected as usize].unwrap_or_default() * t;
        for (i, offset) in self.start.left.iter().enumerate() {
            if let Some(x) = offset {
                let x = x - travel;
                if x < width && x + width > 0. {
                    left[i] = Some(x);
                }
            }
        }
        Frame { indicator: mix(self.start.indicator, self.selected as f32), left }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_and_high_dpi_proportions() {
        let original = Dashboard::new(1920., 1080., 1., 1770.);
        assert_eq!(original.size(), (870., 510.));
        let desktop = Dashboard::new(2880., 1800., 1.75, 2618.);
        assert_eq!(desktop.size(), (1309., 850.));
        let portrait = Dashboard::new(1080., 1920., 1.25, 900.);
        assert!(portrait.size().0 <= 900.);
    }

    #[test]
    fn rapid_changes_never_overlap_pages() {
        let mut d = Dashboard::new(2880., 1800., 1.75, 2618.);
        for tab in [1, 2, 0, 3, 1, 0, 2, 3] {
            let before = d.frame();
            d.select(tab);
            assert_eq!(before.left, d.frame().left);
            for _ in 0..9 {
                d.step(1. / 144.);
                let frame = d.frame();
                let mut spans: Vec<_> = frame.left.iter().flatten().map(|&x| (x, x + d.size().0)).collect();
                spans.sort_by(|a, b| a.0.total_cmp(&b.0));
                for pair in spans.windows(2) {
                    assert!(pair[0].1 <= pair[1].0 + 0.01);
                }
            }
        }
    }

    #[test]
    fn tabs_slide_and_reverse_inside_a_fixed_viewport() {
        let mut d = Dashboard::new(2880., 1800., 1.75, 2618.);
        let size = d.size();
        d.select(2);
        d.step(0.075);
        let before = d.frame();
        assert!(before.left[0].unwrap() < 0. && before.left[2].unwrap() > 0.);
        assert!(before.left[1].is_none());
        d.select(0);
        let after = d.frame();
        assert_eq!(before.left, after.left);
        assert_eq!(before.indicator, after.indicator);
        for i in [3, 1, 2, 0] {
            d.select(i);
            for _ in 0..60 {
                d.step(1. / 144.);
                assert_eq!(d.size(), size);
            }
            let frame = d.frame();
            assert!(!d.active());
            assert_eq!(frame.left[i as usize], Some(0.));
        }
    }
}
