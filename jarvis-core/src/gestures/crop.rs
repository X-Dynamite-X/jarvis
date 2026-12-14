//! What the hand and body models share: MediaPipe's SSD detectors (anchors, decoding,
//! non-maximum suppression), the letterboxed detector input, and turned square crops for
//! the landmark models.

use std::f32::consts::PI;

use super::camera::Frame;

/// A square of the frame, turned so the hand (or body) stands upright in the crop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Roi {
    pub cx: f32,
    pub cy: f32,
    pub size: f32,
    /// Radians, clockwise on the screen.
    pub angle: f32,
}

impl Roi {
    /// The crop's x and y axes in the frame.
    pub fn axes(self) -> ((f32, f32), (f32, f32)) {
        let (sin, cos) = self.angle.sin_cos();
        ((cos, sin), (-sin, cos))
    }

    /// A point of the crop (0..1 each way) in frame pixels.
    pub fn point_at(self, u: f32, v: f32) -> (f32, f32) {
        let ((ax, ay), (bx, by)) = self.axes();
        let (a, b) = ((u - 0.5) * self.size, (v - 0.5) * self.size);
        (self.cx + ax * a + bx * b, self.cy + ay * a + by * b)
    }

    /// The square around `points` seen along `angle`, moved `shift_y` of its height towards
    /// the top of the crop and grown `scale` times, as MediaPipe's RectTransformationCalculator
    /// does (shift_x 0, square_long).
    pub fn around(points: &[(f32, f32)], angle: f32, shift_y: f32, scale: f32) -> Self {
        let unturned = Self { cx: 0.0, cy: 0.0, size: 1.0, angle };
        let ((ax, ay), (bx, by)) = unturned.axes();
        let (mut a_min, mut a_max, mut b_min, mut b_max) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for &(x, y) in points {
            let (a, b) = (x * ax + y * ay, x * bx + y * by);
            a_min = a_min.min(a);
            a_max = a_max.max(a);
            b_min = b_min.min(b);
            b_max = b_max.max(b);
        }
        let (width, height) = (a_max - a_min, b_max - b_min);
        let (a, b) = ((a_min + a_max) / 2.0, (b_min + b_max) / 2.0 + shift_y * height);
        Self { cx: ax * a + bx * b, cy: ay * a + by * b, size: width.max(height) * scale, angle }
    }

    /// The crop as the landmark models take it: `size`×`size` RGB, 0..1, rows first.
    pub fn input(self, frame: &Frame, size: usize) -> Vec<f32> {
        let side = size as f32;
        let mut input = Vec::with_capacity(size * size * 3);
        for v in 0..size {
            for u in 0..size {
                let (x, y) = self.point_at((u as f32 + 0.5) / side, (v as f32 + 0.5) / side);
                input.extend(frame.sample(x - 0.5, y - 0.5));
            }
        }
        input
    }
}

/// Turn that makes the line from `from` to `to` point up, as MediaPipe computes it.
pub fn upright(from: (f32, f32), to: (f32, f32)) -> f32 {
    let angle = PI / 2.0 - (-(to.1 - from.1)).atan2(to.0 - from.0);
    angle - 2.0 * PI * ((angle + PI) / (2.0 * PI)).floor()
}

/// SSD anchor centres for a square input of `size`: for each (stride, anchors per cell),
/// row by row.
pub fn anchors(size: usize, layers: &[(usize, usize)]) -> Vec<(f32, f32)> {
    let mut out = vec![];
    for &(stride, per_cell) in layers {
        let cells = size / stride;
        for y in 0..cells {
            for x in 0..cells {
                let centre = ((x as f32 + 0.5) / cells as f32, (y as f32 + 0.5) / cells as f32);
                out.extend(std::iter::repeat_n(centre, per_cell));
            }
        }
    }
    out
}

/// How the frame was fitted into the detector's square: frame = (input - pad) / scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Letterbox {
    pub size: usize,
    pub pad: (f32, f32),
    pub scale: f32,
}

impl Letterbox {
    pub fn new(frame: &Frame, size: usize) -> Self {
        let side = size as f32;
        let scale = side / frame.width.max(frame.height) as f32;
        Self { size, pad: ((side - frame.width as f32 * scale) / 2.0, (side - frame.height as f32 * scale) / 2.0), scale }
    }

    /// The input's point (0..1 each way) in frame pixels.
    fn to_frame(self, nx: f32, ny: f32) -> (f32, f32) {
        let side = self.size as f32;
        ((nx * side - self.pad.0) / self.scale, (ny * side - self.pad.1) / self.scale)
    }

    /// The frame fitted into the square, RGB 0..1, as `[size, size, 3]` rows (`channels_first`
    /// false) or as three `[size, size]` planes.
    pub fn input(self, frame: &Frame, channels_first: bool) -> Vec<f32> {
        let n = self.size * self.size;
        let mut input = vec![0.0; n * 3];
        for v in 0..self.size {
            for u in 0..self.size {
                let x = (u as f32 + 0.5 - self.pad.0) / self.scale - 0.5;
                let y = (v as f32 + 0.5 - self.pad.1) / self.scale - 0.5;
                let rgb = frame.sample(x, y);
                let at = v * self.size + u;
                for (c, value) in rgb.into_iter().enumerate() {
                    input[if channels_first { c * n + at } else { at * 3 + c }] = value;
                }
            }
        }
        input
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Detection {
    /// x1, y1, x2, y2 in frame pixels.
    pub rect: [f32; 4],
    /// The detector's keypoints, in frame pixels.
    pub keypoints: Vec<(f32, f32)>,
    pub score: f32,
}

fn overlap(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let w = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let h = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let both = w * h;
    let area = |r: &[f32; 4]| (r[2] - r[0]) * (r[3] - r[1]);
    both / (area(a) + area(b) - both).max(f32::EPSILON)
}

/// The detections in an SSD detector's raw output (`boxes`: 4 box numbers then x, y per
/// keypoint, for each anchor; `scores`: one logit each), above `min_score`, after
/// non-maximum suppression at `max_overlap`.
pub fn decode(boxes: &[f32], scores: &[f32], anchors: &[(f32, f32)], fit: Letterbox, min_score: f32, max_overlap: f32) -> Vec<Detection> {
    let per = boxes.len() / anchors.len().max(1);
    let size = fit.size as f32;
    let mut found: Vec<Detection> = anchors
        .iter()
        .zip(scores)
        .enumerate()
        .filter_map(|(i, (&(ax, ay), &raw))| {
            let score = 1.0 / (1.0 + (-raw.clamp(-100.0, 100.0)).exp());
            if score < min_score {
                return None;
            }
            let d = &boxes[i * per..(i + 1) * per];
            let (cx, cy, w, h) = (d[0] / size + ax, d[1] / size + ay, d[2] / size, d[3] / size);
            let (x1, y1) = fit.to_frame(cx - w / 2.0, cy - h / 2.0);
            let (x2, y2) = fit.to_frame(cx + w / 2.0, cy + h / 2.0);
            let keypoints = d[4..].chunks(2).map(|p| fit.to_frame(p[0] / size + ax, p[1] / size + ay)).collect();
            Some(Detection { rect: [x1, y1, x2, y2], keypoints, score })
        })
        .collect();
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Detection> = vec![];
    for detection in found {
        if kept.iter().all(|k| overlap(&k.rect, &detection.rect) < max_overlap) {
            kept.push(detection);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hand_pointing_up_needs_no_turn() {
        assert!(upright((100.0, 200.0), (100.0, 100.0)).abs() < 1e-6);
        // Pointing right: the crop turns a quarter, and its "up" is the frame's right.
        let angle = upright((100.0, 100.0), (200.0, 100.0));
        assert!((angle - PI / 2.0).abs() < 1e-6);
        let roi = Roi { cx: 0.0, cy: 0.0, size: 2.0, angle };
        let (x, y) = roi.point_at(0.5, 0.0);
        assert!((x - 1.0).abs() < 1e-5 && y.abs() < 1e-5);
    }

    #[test]
    fn anchor_grids() {
        let palm = anchors(192, &[(8, 2), (16, 6)]);
        assert_eq!(palm.len(), 2016);
        assert_eq!(palm[0], (0.5 / 24.0, 0.5 / 24.0));
        assert_eq!(palm[1152], (0.5 / 12.0, 0.5 / 12.0));
        assert_eq!(anchors(224, &[(8, 2), (16, 2), (32, 6)]).len(), 2254);
    }

    #[test]
    fn detections_are_decoded_and_overlaps_dropped() {
        let anchors = vec![(0.5, 0.5), (0.5, 0.5), (0.1, 0.1)];
        let mut boxes = vec![0.0; 3 * 8];
        for i in 0..3 {
            boxes[i * 8 + 2] = 38.4; // width 0.2 of the input
            boxes[i * 8 + 3] = 38.4;
            boxes[i * 8 + 7] = -19.2; // keypoint 1 is 0.1 above the anchor
        }
        let fit = Letterbox { size: 192, pad: (0.0, 0.0), scale: 1.0 };
        let found = decode(&boxes, &[3.0, 2.0, -3.0], &anchors, fit, 0.5, 0.3);
        assert_eq!(found.len(), 1, "the second overlaps the first, the third scores too low");
        let one = &found[0];
        assert!((one.rect[0] - 76.8).abs() < 1e-3 && (one.rect[2] - 115.2).abs() < 1e-3);
        assert_eq!(one.keypoints.len(), 2);
        assert!((one.keypoints[1].1 - 76.8).abs() < 1e-3 && (one.keypoints[0].1 - 96.0).abs() < 1e-3);
        assert!((one.score - 0.9526).abs() < 1e-3);
    }

    #[test]
    fn letterbox_planes_and_rows() {
        let frame = Frame { width: 2, height: 1, rgb: vec![255, 0, 0, 255, 0, 0] };
        let fit = Letterbox::new(&frame, 2);
        assert_eq!(fit.pad, (0.0, 0.5));
        let rows = fit.input(&frame, false);
        let planes = fit.input(&frame, true);
        // Red is the first value of each pixel in rows, the first plane in planes.
        assert_eq!(rows[0], planes[0]);
        assert_eq!(rows[3], planes[1]);
        assert_eq!(planes[4..].iter().sum::<f32>(), 0.0, "no green or blue");
    }
}
