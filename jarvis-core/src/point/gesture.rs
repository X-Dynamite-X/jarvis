//! Spotting a circle drawn with the mouse while the talk key is held.
//!
//! The cursor's path is kept for two seconds. A circle is a stretch of that path that comes
//! back near where it started and encloses a real area: a line scribbled back and forth
//! closes too, but encloses nothing.

/// The smallest circle, in pixels per side: smaller ones are a shaky hand, not pointing.
pub const MIN_SIDE: f64 = 60.0;
/// Points older than this are forgotten, so a slow wander never closes into a circle.
const WINDOW_MS: u64 = 2_000;
/// A point this close to the last one kept adds nothing.
const STEP: f64 = 4.0;
/// A circle has at least this many kept points.
const MIN_POINTS: usize = 8;
/// The enclosed area, as a share of the circle's box: a round circle is about 0.78,
/// a squashed one 0.5, a line drawn back and forth close to 0.
const MIN_FILL: f64 = 0.35;
/// The narrow side of the box against the wide one.
const MIN_ASPECT: f64 = 0.2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Box2 {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
    ms: u64,
}

fn distance(a: Point, b: Point) -> f64 {
    (a.x - b.x).hypot(a.y - b.y)
}

/// Area enclosed by a path, closed from its last point back to its first (shoelace).
fn enclosed_area(points: &[Point]) -> f64 {
    let closing = points.last().zip(points.first()).map_or(0.0, |(a, b)| a.x * b.y - b.x * a.y);
    let sum: f64 = points.windows(2).map(|w| w[0].x * w[1].y - w[1].x * w[0].y).sum();
    ((sum + closing) / 2.0).abs()
}

#[derive(Default)]
pub struct CircleSpotter {
    points: Vec<Point>,
}

impl CircleSpotter {
    /// Forget the path: the mouse button went down (a drag, not pointing), or a circle was taken.
    pub fn reset(&mut self) {
        self.points.clear();
    }

    /// Add where the cursor is at `ms` (any steady clock). Returns the box of a circle that
    /// this point closes; the path then starts again from here.
    pub fn push(&mut self, x: f64, y: f64, ms: u64) -> Option<Box2> {
        let point = Point { x, y, ms };
        if self.points.last().is_some_and(|last| distance(*last, point) < STEP) {
            return None;
        }
        self.points.push(point);
        let fresh = self.points.iter().position(|p| ms.saturating_sub(p.ms) <= WINDOW_MS).unwrap_or(0);
        self.points.drain(..fresh);
        let found = self.closed_loop();
        if found.is_some() {
            self.points.drain(..self.points.len() - 1);
        }
        found
    }

    /// The smallest loop that ends at the newest point, when one does.
    fn closed_loop(&self) -> Option<Box2> {
        let n = self.points.len();
        if n < MIN_POINTS {
            return None;
        }
        let end = self.points[n - 1];
        let (mut left, mut right, mut top, mut bottom) = (end.x, end.x, end.y, end.y);
        for start in (0..n - 1).rev() {
            let p = self.points[start];
            (left, right, top, bottom) = (left.min(p.x), right.max(p.x), top.min(p.y), bottom.max(p.y));
            if n - start < MIN_POINTS {
                continue;
            }
            let (width, height) = (right - left, bottom - top);
            if width < MIN_SIDE || height < MIN_SIDE || width.min(height) < MIN_ASPECT * width.max(height) {
                continue;
            }
            // Closed: back within a quarter of the circle's size from where it began.
            if distance(p, end) > 0.25 * width.min(height) {
                continue;
            }
            if enclosed_area(&self.points[start..]) >= MIN_FILL * width * height {
                return Some(Box2 { x: left, y: top, width, height });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A path of `turns` around an ellipse centred on `c` with radii `r`, 60 points spread
    /// over `(start, duration)` in milliseconds.
    fn ellipse(spotter: &mut CircleSpotter, c: (f64, f64), r: (f64, f64), turns: f64, (start_ms, ms): (u64, u64)) -> Vec<Box2> {
        let ((cx, cy), (rx, ry)) = (c, r);
        let steps = 60;
        (0..=steps)
            .filter_map(|i| {
                let a = turns * std::f64::consts::TAU * i as f64 / steps as f64;
                spotter.push(cx + rx * a.cos(), cy + ry * a.sin(), start_ms + ms * i / steps)
            })
            .collect()
    }

    #[test]
    fn a_circle_is_spotted_once_with_its_box() {
        let mut spotter = CircleSpotter::default();
        let found = ellipse(&mut spotter, (500.0, 300.0), (80.0, 80.0), 1.05, (0, 900));
        assert_eq!(found.len(), 1);
        let b = found[0];
        assert!((b.x - 420.0).abs() < 6.0 && (b.y - 220.0).abs() < 6.0, "{b:?}");
        assert!((b.width - 160.0).abs() < 8.0 && (b.height - 160.0).abs() < 8.0, "{b:?}");
    }

    #[test]
    fn two_circles_are_two_shots() {
        let mut spotter = CircleSpotter::default();
        let mut found = ellipse(&mut spotter, (300.0, 300.0), (70.0, 50.0), 1.05, (0, 800));
        found.extend(ellipse(&mut spotter, (900.0, 500.0), (90.0, 90.0), 1.05, (5_000, 800)));
        assert_eq!(found.len(), 2);
        assert!(found[1].x > 800.0);
    }

    #[test]
    fn a_small_circle_is_a_shaky_hand() {
        let mut spotter = CircleSpotter::default();
        assert!(ellipse(&mut spotter, (500.0, 300.0), (20.0, 20.0), 1.2, (0, 600)).is_empty());
    }

    #[test]
    fn a_line_back_and_forth_is_not_a_circle() {
        let mut spotter = CircleSpotter::default();
        let found: Vec<Box2> = (0..120)
            .filter_map(|i| {
                let t = (i % 40) as f64 / 20.0;
                let x = if t <= 1.0 { t } else { 2.0 - t } * 300.0;
                spotter.push(100.0 + x, 200.0 + x * 0.3, i * 15)
            })
            .collect();
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn a_slow_arc_is_forgotten_before_it_closes() {
        let mut spotter = CircleSpotter::default();
        assert!(ellipse(&mut spotter, (500.0, 300.0), (100.0, 100.0), 1.05, (0, 6_000)).is_empty());
    }

    #[test]
    fn a_drag_resets_the_path() {
        let mut spotter = CircleSpotter::default();
        let steps = 60;
        let mut found = vec![];
        for i in 0..=steps {
            if i == 40 {
                spotter.reset();
            }
            let a = 1.05 * std::f64::consts::TAU * i as f64 / steps as f64;
            found.extend(spotter.push(500.0 + 80.0 * a.cos(), 300.0 + 80.0 * a.sin(), i * 15));
        }
        assert!(found.is_empty());
    }
}
