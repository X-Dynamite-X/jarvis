//! The One Euro filter (Casiez, Roussel & Vogel, CHI 2012): smooths a shaking hand when it
//! is nearly still, and follows it closely when it moves fast, so the pointer is steady
//! without lagging behind.

use std::f32::consts::PI;

#[derive(Debug, Clone, Copy)]
pub struct OneEuro {
    /// Smoothing at rest (Hz): lower is steadier.
    min_cutoff: f32,
    /// How quickly smoothing gives way to speed: higher lags less.
    beta: f32,
    last: Option<(f32, f32, f32)>,
}

fn alpha(cutoff: f32, dt: f32) -> f32 {
    let tau = 1.0 / (2.0 * PI * cutoff);
    1.0 / (1.0 + tau / dt)
}

impl OneEuro {
    /// Tuned for positions from 0 to 1 (a hand across the camera's view in about a second).
    pub fn new() -> Self {
        Self { min_cutoff: 1.2, beta: 8.0, last: None }
    }

    /// The smoothed value of `x` at time `t` (seconds).
    pub fn filter(&mut self, t: f32, x: f32) -> f32 {
        let Some((t0, x0, speed0)) = self.last else {
            self.last = Some((t, x, 0.0));
            return x;
        };
        let dt = (t - t0).max(1e-3);
        let speed = speed0 + alpha(1.0, dt) * ((x - x0) / dt - speed0);
        let cutoff = self.min_cutoff + self.beta * speed.abs();
        let smooth = x0 + alpha(cutoff, dt) * (x - x0);
        self.last = Some((t, smooth, speed));
        smooth
    }

    pub fn reset(&mut self) {
        self.last = None;
    }
}

/// A One Euro filter for each of x and y.
#[derive(Debug, Clone, Copy)]
pub struct Smooth2 {
    x: OneEuro,
    y: OneEuro,
}

impl Default for Smooth2 {
    fn default() -> Self {
        Self { x: OneEuro::new(), y: OneEuro::new() }
    }
}

impl Smooth2 {
    pub fn filter(&mut self, t: f32, (x, y): (f32, f32)) -> (f32, f32) {
        (self.x.filter(t, x), self.y.filter(t, y))
    }

    pub fn reset(&mut self) {
        self.x.reset();
        self.y.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shaking_is_calmed_and_moving_is_followed() {
        let mut still = OneEuro::new();
        let shaky: Vec<f32> = (0..40).map(|i| still.filter(i as f32 / 20.0, 0.5 + if i % 2 == 0 { 0.01 } else { -0.01 })).collect();
        let spread = shaky[20..].iter().fold(0.0f32, |m, v| m.max((v - 0.5).abs()));
        assert!(spread < 0.006, "a 0.01 shake left {spread}");

        let mut moving = OneEuro::new();
        let mut last = 0.0;
        for i in 0..20 {
            last = moving.filter(i as f32 / 20.0, i as f32 * 0.04);
        }
        assert!(last > 0.76 * 0.85, "a fast move is followed: {last} of 0.76");
    }

    #[test]
    fn the_first_value_passes_and_reset_forgets() {
        let mut f = OneEuro::new();
        assert_eq!(f.filter(0.0, 0.3), 0.3);
        f.reset();
        assert_eq!(f.filter(1.0, 0.9), 0.9);
    }
}
