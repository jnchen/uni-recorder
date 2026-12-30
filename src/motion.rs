//! Small motion helpers for the recorder UI.
//!
//! These recreate a few ideas from web motion libraries without depending on
//! them: cubic-bezier easing, critically damped springs, and short timed
//! transitions.

/// CSS `cubic-bezier(0.2, 0, 0, 1)` — short ease-out used for chip fades.
pub const EASE_STANDARD: (f32, f32, f32, f32) = (0.2, 0.0, 0.0, 1.0);
/// CSS `cubic-bezier(0.22, 1, 0.36, 1)` — emphasized ease-out for layout moves.
pub const EASE_EMPHASIZED: (f32, f32, f32, f32) = (0.22, 1.0, 0.36, 1.0);

pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let mut t = x;
    for _ in 0..8 {
        let current = sample_curve(x1, x2, t) - x;
        let slope = sample_derivative(x1, x2, t);
        if slope.abs() < 1e-5 {
            break;
        }
        t = (t - current / slope).clamp(0.0, 1.0);
    }
    sample_curve(y1, y2, t)
}

pub fn ease(curve: (f32, f32, f32, f32), t: f32) -> f32 {
    cubic_bezier(curve.0, curve.1, curve.2, curve.3, t)
}

fn sample_curve(a: f32, b: f32, t: f32) -> f32 {
    let u = 1.0 - t;
    3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
}

fn sample_derivative(a: f32, b: f32, t: f32) -> f32 {
    let u = 1.0 - t;
    3.0 * u * u * a + 6.0 * u * t * (b - a) + 3.0 * t * t * (1.0 - b)
}

#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
}

impl Spring {
    pub fn new(value: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
        }
    }

    pub fn step(&mut self, target: f32, dt: f32, stiffness: f32, damping: f32) {
        let dt = dt.clamp(0.0, 0.05);
        let force = (target - self.value) * stiffness - self.velocity * damping;
        self.velocity += force * dt;
        self.value += self.velocity * dt;
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Timed {
    started: f64,
    duration: f32,
    curve: (f32, f32, f32, f32),
}

impl Timed {
    pub fn start(now: f64, duration: f32, curve: (f32, f32, f32, f32)) -> Self {
        Self {
            started: now,
            duration: duration.max(0.001),
            curve,
        }
    }

    pub fn progress(&self, now: f64) -> f32 {
        let t = ((now - self.started) as f32 / self.duration).clamp(0.0, 1.0);
        ease(self.curve, t)
    }

}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bezier_endpoints_are_exact() {
        assert_eq!(ease(EASE_STANDARD, 0.0), 0.0);
        assert_eq!(ease(EASE_STANDARD, 1.0), 1.0);
        assert_eq!(ease(EASE_EMPHASIZED, 0.0), 0.0);
        assert_eq!(ease(EASE_EMPHASIZED, 1.0), 1.0);
    }

    #[test]
    fn emphasized_curve_eases_out() {
        let mid = ease(EASE_EMPHASIZED, 0.5);
        assert!(mid > 0.5, "emphasized ease-out should be past halfway at t=0.5, got {mid}");
    }

    #[test]
    fn spring_settles_toward_target() {
        let mut spring = Spring::new(0.0);
        for _ in 0..40 {
            spring.step(10.0, 1.0 / 60.0, 180.0, 22.0);
        }
        assert!((spring.value - 10.0).abs() < 0.4);
    }
}
