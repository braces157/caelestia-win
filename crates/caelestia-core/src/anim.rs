//! Exact upstream Caelestia animation curves (`tokens.hpp` / `Anim.qml`),
//! elastic workspace trailing indicator, and critically/under-damped springs.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimCurve {
    Standard,
    StandardAccel,
    StandardDecel,
    Emphasized,
    EmphasizedAccel,
    EmphasizedDecel,
    ExpressiveFastSpatial,
    ExpressiveDefaultSpatial,
    ExpressiveSlowSpatial,
    ExpressiveFastEffects,
    ExpressiveDefaultEffects,
    ExpressiveSlowEffects,
}

impl AnimCurve {
    /// Default duration in seconds matching upstream `AnimDurationTokens`.
    pub const fn default_duration_s(self) -> f32 {
        match self {
            Self::Standard | Self::StandardAccel | Self::StandardDecel => 0.400,
            Self::Emphasized | Self::EmphasizedAccel | Self::EmphasizedDecel => 0.400,
            Self::ExpressiveFastSpatial => 0.350,
            Self::ExpressiveDefaultSpatial => 0.500,
            Self::ExpressiveSlowSpatial => 0.650,
            Self::ExpressiveFastEffects => 0.150,
            Self::ExpressiveDefaultEffects => 0.200,
            Self::ExpressiveSlowEffects => 0.300,
        }
    }

    /// Evaluates the exact upstream cubic-Bezier easing curve at normalized time `t in [0, 1]`.
    /// Note: expressive spatial curves intentionally overshoot `> 1.0` for tactile bounce!
    pub fn sample(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }
        match self {
            // Upstream emphasized is a 2-segment cubic Bezier joined at (1/6, 0.4):
            // [0.05, 0, 2/15, 0.06, 1/6, 0.4] and [5/24, 0.82, 0.25, 1, 1, 1]
            Self::Emphasized => {
                let split_x = 1.0 / 6.0;
                if t <= split_x {
                    let local_t = t / split_x;
                    cubic_bezier_y(0.05 / split_x, 0.0, (2.0 / 15.0) / split_x, 0.06 / 0.4, local_t) * 0.4
                } else {
                    let local_t = (t - split_x) / (1.0 - split_x);
                    0.4 + cubic_bezier_y(
                        (5.0 / 24.0 - split_x) / (1.0 - split_x),
                        (0.82 - 0.4) / 0.6,
                        (0.25 - split_x) / (1.0 - split_x),
                        1.0,
                        local_t,
                    ) * 0.6
                }
            }
            Self::EmphasizedAccel => cubic_bezier_y(0.3, 0.0, 0.8, 0.15, t),
            Self::EmphasizedDecel => cubic_bezier_y(0.05, 0.7, 0.1, 1.0, t),
            Self::Standard => cubic_bezier_y(0.2, 0.0, 0.0, 1.0, t),
            Self::StandardAccel => cubic_bezier_y(0.3, 0.0, 1.0, 1.0, t),
            Self::StandardDecel => cubic_bezier_y(0.0, 0.0, 0.0, 1.0, t),
            Self::ExpressiveFastSpatial => cubic_bezier_y(0.42, 1.67, 0.21, 0.9, t),
            Self::ExpressiveDefaultSpatial => cubic_bezier_y(0.38, 1.21, 0.22, 1.0, t),
            Self::ExpressiveSlowSpatial => cubic_bezier_y(0.39, 1.29, 0.35, 0.98, t),
            Self::ExpressiveFastEffects => cubic_bezier_y(0.31, 0.94, 0.34, 1.0, t),
            Self::ExpressiveDefaultEffects => cubic_bezier_y(0.34, 0.80, 0.34, 1.0, t),
            Self::ExpressiveSlowEffects => cubic_bezier_y(0.34, 0.88, 0.34, 1.0, t),
        }
    }
}

/// Evaluates cubic Bezier `(0,0) -> (x1,y1) -> (x2,y2) -> (1,1)` at horizontal coordinate `x`.
fn cubic_bezier_y(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    // Solve B_x(u) = x via Newton-Raphson with bisection fallback
    let mut u = x;
    for _ in 0..6 {
        let bx = bezier_eval(x1, x2, u) - x;
        if bx.abs() < 1e-5 {
            break;
        }
        let dbx = bezier_deriv(x1, x2, u);
        if dbx.abs() < 1e-6 {
            break;
        }
        u = (u - bx / dbx).clamp(0.0, 1.0);
    }
    if (bezier_eval(x1, x2, u) - x).abs() > 1e-4 {
        let mut lo = 0.0_f32;
        let mut hi = 1.0_f32;
        for _ in 0..16 {
            let mid = 0.5 * (lo + hi);
            if bezier_eval(x1, x2, mid) < x {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        u = 0.5 * (lo + hi);
    }
    bezier_eval(y1, y2, u)
}

#[inline]
fn bezier_eval(p1: f32, p2: f32, u: f32) -> f32 {
    let inv = 1.0 - u;
    3.0 * inv * inv * u * p1 + 3.0 * inv * u * u * p2 + u * u * u
}

#[inline]
fn bezier_deriv(p1: f32, p2: f32, u: f32) -> f32 {
    let inv = 1.0 - u;
    3.0 * inv * inv * p1 + 6.0 * inv * u * (p2 - p1) + 3.0 * u * u * (1.0 - p2)
}

#[derive(Clone, Copy, Debug)]
pub struct TimedAnim {
    pub from: f32,
    pub to: f32,
    pub value: f32,
    pub elapsed: f32,
    pub duration: f32,
    pub curve: AnimCurve,
    pub active: bool,
}

impl TimedAnim {
    pub fn new(initial: f32, curve: AnimCurve) -> Self {
        Self {
            from: initial,
            to: initial,
            value: initial,
            elapsed: 0.0,
            duration: curve.default_duration_s(),
            curve,
            active: false,
        }
    }

    pub fn set_target(&mut self, target: f32, duration_s: f32, curve: AnimCurve) {
        if (self.to - target).abs() < 1e-4 && !self.active {
            self.value = target;
            return;
        }
        if (self.to - target).abs() < 1e-4 && self.active {
            return;
        }
        self.from = self.value;
        self.to = target;
        self.elapsed = 0.0;
        self.duration = duration_s.max(0.001);
        self.curve = curve;
        self.active = true;
    }

    pub fn snap(&mut self, value: f32) {
        self.from = value;
        self.to = value;
        self.value = value;
        self.elapsed = 0.0;
        self.active = false;
    }

    /// Advances by `dt` seconds. Returns `true` if `value` changed (including the final settling frame!).
    pub fn step(&mut self, dt: f32) -> bool {
        if !self.active {
            return false;
        }
        self.elapsed += dt.max(0.0);
        if self.elapsed >= self.duration {
            self.value = self.to;
            self.active = false;
            return true;
        }
        let p = self.curve.sample(self.elapsed / self.duration);
        self.value = self.from + (self.to - self.from) * p;
        true
    }
}

/// Advance all channels in a group on the same frame, including settling frames.
/// A short-circuiting any() would leave the remaining channels frozen.
pub fn step_all<const N: usize>(channels: [&mut TimedAnim; N], dt: f32) -> bool {
    let mut changed = false;
    for channel in channels {
        changed |= channel.step(dt);
    }
    changed
}

/// Damped harmonic spring (used for tactile elastic motion and smooth interruption).
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub stiffness: f32,
    pub damping: f32,
    pub active: bool,
}

impl Spring {
    pub fn new(initial: f32, stiffness: f32, damping: f32) -> Self {
        Self { value: initial, velocity: 0.0, target: initial, stiffness, damping, active: false }
    }

    pub fn set_target(&mut self, target: f32) {
        if (self.target - target).abs() > 1e-4 || (self.value - target).abs() > 1e-4 {
            self.target = target;
            self.active = true;
        }
    }

    pub fn step(&mut self, dt: f32) -> bool {
        if !self.active {
            return false;
        }
        // Sub-step for numerical stability even at large dt spikes
        let dt = dt.clamp(0.0, 0.05);
        let substeps = 4;
        let h = dt / substeps as f32;
        for _ in 0..substeps {
            let force = -self.stiffness * (self.value - self.target) - self.damping * self.velocity;
            self.velocity += force * h;
            self.value += self.velocity * h;
        }
        if (self.value - self.target).abs() < 0.02 && self.velocity.abs() < 0.05 {
            self.value = self.target;
            self.velocity = 0.0;
            self.active = false;
            return true;
        }
        true
    }
}

/// Two independently timed edges keep the active capsule stretched in the
/// direction of travel. Measure distance in rows so DPI scales cancel out.
#[derive(Clone, Copy, Debug)]
pub struct WorkspaceTrailAnim {
    pub start: TimedAnim,
    pub end: TimedAnim,
    pub initialized: bool,
}

impl WorkspaceTrailAnim {
    pub fn new() -> Self {
        Self {
            start: TimedAnim::new(0.0, AnimCurve::ExpressiveDefaultSpatial),
            end: TimedAnim::new(0.0, AnimCurve::ExpressiveDefaultSpatial),
            initialized: false,
        }
    }

    pub fn set_bounds(&mut self, new_start: f32, new_end: f32, trail_enabled: bool) {
        if !self.initialized {
            self.start.snap(new_start);
            self.end.snap(new_end);
            self.initialized = true;
            return;
        }
        let delta = 0.5 * (new_start + new_end - self.start.value - self.end.value);
        // A switch between unequal slots should take the same time in either
        // direction. The 4dp gap adds at most 20% to an adjacent move (20dp
        // compact slots). Only add time when crossing intervening slots.
        let mean_height = 0.5 * ((self.end.value - self.start.value) + (new_end - new_start));
        let rows = delta.abs() / mean_height.max(1.);
        // With the two standard curves, 192ms gives the reference's ~104ms
        // from 10% to 90% center travel, leaving time to settle at the end.
        let lead = 0.192 + 0.100 * (rows - 1.2).clamp(0., 1.5);
        let trail = if trail_enabled { lead * 1.35 } else { lead };
        self.start.set_target(new_start, if delta < 0. { lead } else { trail }, AnimCurve::Standard);
        self.end.set_target(new_end, if delta < 0. { trail } else { lead }, AnimCurve::Standard);
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let a = self.start.step(dt);
        let b = self.end.step(dt);
        a || b
    }

    pub fn is_active(&self) -> bool {
        self.start.active || self.end.active
    }
}

impl Default for WorkspaceTrailAnim {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expressive_spatial_overshoots_and_settles() {
        let mut saw_overshoot = false;
        for i in 1..100 {
            let y = AnimCurve::ExpressiveDefaultSpatial.sample(i as f32 / 100.0);
            if y > 1.005 {
                saw_overshoot = true;
            }
        }
        assert!(saw_overshoot, "expressiveDefaultSpatial should overshoot > 1.0");
        assert_eq!(AnimCurve::ExpressiveDefaultSpatial.sample(0.0), 0.0);
        assert_eq!(AnimCurve::ExpressiveDefaultSpatial.sample(1.0), 1.0);
    }

    #[test]
    fn workspace_trail_stretches_during_switch() {
        let mut trail = WorkspaceTrailAnim::new();
        trail.set_bounds(0.0, 24.0, true);
        assert!(!trail.is_active());
        trail.set_bounds(72.0, 96.0, true);
        assert!(trail.is_active());
        // Mid-way through animation, end leads start so pill stretches wider than 24px
        for _ in 0..15 {
            trail.step(1.0 / 60.0);
        }
        let height_mid = trail.end.value - trail.start.value;
        assert!(height_mid > 28.0, "expected elastic stretch > 28px, got {height_mid:.2}");
        for _ in 0..60 {
            trail.step(1.0 / 60.0);
        }
        assert!(!trail.is_active());
        assert!((trail.start.value - 72.0).abs() < 0.01);
        assert!((trail.end.value - 96.0).abs() < 0.01);
    }

    #[test]
    fn adjacent_workspace_center_tracks_reference_in_both_directions() {
        // 10% to 50% and 90% in the demo take about 27ms and 104ms.
        // Sample the same 240Hz timeline as the compositor keyframes.
        for (a, b) in [(20., 20.), (26., 38.), (38., 26.), (38., 38.)] {
            for scale in [1., 1.25, 1.75, 2.] {
                let low = (0., a * scale);
                let high = ((a + 4.) * scale, (a + 4. + b) * scale);
                for (from, to) in [(low, high), (high, low)] {
                    let mut motion = WorkspaceTrailAnim::new();
                    motion.set_bounds(from.0, from.1, true);
                    motion.set_bounds(to.0, to.1, true);
                    let mut crossings = [0; 3];
                    let mut previous = 0.;
                    for frame in 1..=96 {
                        motion.step(1. / 240.);
                        let progress = (motion.start.value + motion.end.value - from.0 - from.1)
                            / (to.0 + to.1 - from.0 - from.1);
                        assert!(progress >= previous && progress <= 1.00001);
                        previous = progress;
                        for (tick, threshold) in crossings.iter_mut().zip([0.1, 0.5, 0.9]) {
                            if *tick == 0 && progress >= threshold {
                                *tick = frame;
                            }
                        }
                    }
                    let [early, mid, late] = crossings;
                    assert!((5..=8).contains(&(mid - early)), "{crossings:?}");
                    assert!((23..=27).contains(&(late - early)), "{crossings:?}");
                    assert_eq!((motion.start.value, motion.end.value), to);
                }
            }
        }
    }

    #[test]
    fn workspace_motion_matches_across_scales_and_reverses_continuously() {
        for hz in [60., 90., 120., 144., 165., 240.] {
            for scale in [1., 1.25, 1.75, 2.] {
                let mut motion = WorkspaceTrailAnim::new();
                motion.set_bounds(6. * scale, 44. * scale, true);
                motion.set_bounds(48. * scale, 86. * scale, true);
                for _ in 0..(hz * 0.1_f32).round() as usize {
                    motion.step(1. / hz);
                    // Redraws and duplicate GlazeWM updates cannot restart the trail.
                    motion.set_bounds(48. * scale, 86. * scale, true);
                }
                let edge = (motion.end.value / scale - 44.) / 42.;
                assert!((0.76..0.9).contains(&edge), "leading edge {edge} at {hz} Hz");
                let bounds = (motion.start.value, motion.end.value);
                motion.set_bounds(6. * scale, 44. * scale, true);
                assert_eq!((motion.start.from, motion.end.from), bounds);
                for _ in 0..(hz * 0.5) as usize {
                    motion.step(1. / hz);
                    assert!(motion.start.value >= 6. * scale - 0.001);
                    assert!(motion.end.value - motion.start.value >= 38. * scale - 0.001);
                }
                assert!(!motion.is_active());
                assert_eq!((motion.start.value, motion.end.value), (6. * scale, 44. * scale));
            }
        }
    }

    #[test]
    fn morph_channels_run_concurrently_and_retarget_in_place() {
        let mut channels = [TimedAnim::new(0., AnimCurve::Standard); 4];
        for hz in [60., 120., 144., 240.] {
            for (i, ch) in channels.iter_mut().enumerate() {
                ch.snap(0.);
                ch.set_target((i+1) as f32, 0.3, AnimCurve::Standard);
            }
            let tick = 1. / hz;
            assert!(step_all(channels.each_mut(), tick));
            for ch in &mut channels {
                assert!(ch.value > 0.);
                let current = ch.value;
                ch.set_target(0., 0.2, AnimCurve::Standard);
                assert_eq!(ch.from, current);
            }
            for _ in 0..(0.2 * hz).ceil() as usize + 1 {
                step_all(channels.each_mut(), tick);
            }
            assert!(!step_all(channels.each_mut(), tick));
            assert!(channels.iter().all(|ch| ch.value == 0.));
        }
    }

    #[test]
    fn spring_converges_and_sleeps() {
        let mut sp = Spring::new(0.0, 320.0, 26.0);
        sp.set_target(100.0);
        let mut steps = 0;
        while sp.step(1.0 / 60.0) && steps < 300 {
            steps += 1;
        }
        assert!(!sp.active);
        assert!((sp.value - 100.0).abs() < 0.1);
    }
}
