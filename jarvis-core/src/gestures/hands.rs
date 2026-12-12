//! Hands in a camera frame: MediaPipe's palm detector finds where hands are, and its hand
//! landmark model gives 21 points for each (OpenCV Zoo's ONNX exports, Apache 2.0, built
//! into the program).
//!
//! As in MediaPipe, a hand found once is followed from its own points in the next frame;
//! the palm detector runs again only when a hand is missing.

use ort::session::Session;
use ort::value::Tensor;

use super::camera::Frame;
use super::crop::{anchors, decode, upright, Detection, Letterbox, Roi};

static PALM_MODEL: &[u8] = include_bytes!("../../../models/hands/palm_detection_mediapipe_2023feb.onnx");
static LANDMARK_MODEL: &[u8] = include_bytes!("../../../models/hands/handpose_estimation_mediapipe_2023feb.onnx");

const PALM_SIZE: usize = 192;
const HAND_SIZE: usize = 224;
const PALM_SCORE: f32 = 0.5;
const PALM_OVERLAP: f32 = 0.3;
/// Below this the landmark model has lost the hand.
const HAND_SCORE: f32 = 0.5;
/// The palm detector runs at least this often, for a hand that comes into view.
const REDETECT_EVERY: u32 = 10;

/// A point in the frame: x and y from 0 to 1, z (depth from the wrist) in frame widths.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[derive(Debug, Clone)]
pub struct Hand {
    /// MediaPipe's 21 hand landmarks: 0 the wrist, then four per finger from thumb to little.
    pub points: [Point; 21],
    pub score: f32,
    /// The frame's width over its height: x is 0..1 of the width, y of the height.
    pub aspect: f32,
}

/// A hand found, with its points in frame pixels too (for the next frame's crop).
type Found = (Hand, [(f32, f32); 21]);

/// The landmark model's crop from a palm: keypoint 0 is the wrist, 2 the middle finger's
/// base. The box is upright; MediaPipe turns its centre and size, not the box itself.
fn palm_roi(palm: &Detection) -> Roi {
    let [x1, y1, x2, y2] = palm.rect;
    let (w, h) = (x2 - x1, y2 - y1);
    let angle = upright(palm.keypoints[0], palm.keypoints[2]);
    let ((_, _), (bx, by)) = Roi { cx: 0.0, cy: 0.0, size: 1.0, angle }.axes();
    let (cx, cy) = ((x1 + x2) / 2.0, (y1 + y2) / 2.0);
    Roi { cx: cx - bx * 0.5 * h, cy: cy - by * 0.5 * h, size: w.max(h) * 2.6, angle }
}

/// The next frame's crop, from the hand's points in pixels (MediaPipe's
/// HandLandmarksToRectCalculator, then shift -0.1 and scale 2).
fn hand_roi(points: &[(f32, f32); 21]) -> Roi {
    let middle = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let towards = middle(middle(points[5], points[13]), points[9]);
    let angle = upright(points[0], towards);
    let palm: Vec<(f32, f32)> = [0, 1, 2, 3, 5, 6, 9, 10, 13, 14, 17, 18].iter().map(|&i| points[i]).collect();
    Roi::around(&palm, angle, -0.1, 2.0)
}

pub fn session(bytes: &[u8]) -> anyhow::Result<Session> {
    Ok(Session::builder()?.with_intra_threads(2)?.commit_from_memory(bytes)?)
}

pub struct Tracker {
    palm: Session,
    landmarks: Session,
    anchors: Vec<(f32, f32)>,
    max_hands: usize,
    following: Vec<Roi>,
    frames: u32,
}

impl Tracker {
    pub fn new(max_hands: usize) -> anyhow::Result<Self> {
        Ok(Self {
            palm: session(PALM_MODEL)?,
            landmarks: session(LANDMARK_MODEL)?,
            anchors: anchors(PALM_SIZE, &[(8, 2), (16, 6)]),
            max_hands: max_hands.clamp(1, 2),
            following: vec![],
            frames: 0,
        })
    }

    /// The hands in `frame`, best first.
    pub fn hands(&mut self, frame: &Frame) -> anyhow::Result<Vec<Hand>> {
        self.frames = self.frames.wrapping_add(1);
        let mut rois = std::mem::take(&mut self.following);
        if rois.len() < self.max_hands && (rois.is_empty() || self.frames.is_multiple_of(REDETECT_EVERY)) {
            for palm in self.palms(frame)? {
                let roi = palm_roi(&palm);
                // A palm already followed is not a new hand.
                let new = rois.iter().all(|r| (r.cx - roi.cx).hypot(r.cy - roi.cy) > r.size.min(roi.size) / 3.0);
                if new && rois.len() < self.max_hands {
                    rois.push(roi);
                }
            }
        }
        let mut hands: Vec<(Hand, Roi)> = vec![];
        for roi in rois {
            let Some((hand, pixels)) = self.hand(frame, roi)? else { continue };
            let next = hand_roi(&pixels);
            let same = hands.iter().any(|(_, r)| (r.cx - next.cx).hypot(r.cy - next.cy) < r.size.min(next.size) / 3.0);
            if !same {
                hands.push((hand, next));
            }
        }
        hands.sort_by(|a, b| b.0.score.total_cmp(&a.0.score));
        self.following = hands.iter().map(|(_, roi)| *roi).collect();
        Ok(hands.into_iter().map(|(hand, _)| hand).collect())
    }

    fn palms(&mut self, frame: &Frame) -> anyhow::Result<Vec<Detection>> {
        let fit = Letterbox::new(frame, PALM_SIZE);
        let tensor = Tensor::from_array(([1usize, PALM_SIZE, PALM_SIZE, 3], fit.input(frame, false)))?;
        let name = self.palm.inputs[0].name.clone();
        let outputs = self.palm.run(ort::inputs![name => tensor])?;
        let (_, first) = outputs[0].try_extract_tensor::<f32>()?;
        let (_, second) = outputs[1].try_extract_tensor::<f32>()?;
        let (boxes, scores) = if first.len() > second.len() { (first, second) } else { (second, first) };
        if boxes.len() != self.anchors.len() * 18 || scores.len() != self.anchors.len() {
            anyhow::bail!("the palm model gave {} boxes and {} scores", boxes.len(), scores.len());
        }
        Ok(decode(boxes, scores, &self.anchors, fit, PALM_SCORE, PALM_OVERLAP))
    }

    /// The hand in `roi`, with its points in pixels too; None when there is none.
    fn hand(&mut self, frame: &Frame, roi: Roi) -> anyhow::Result<Option<Found>> {
        let tensor = Tensor::from_array(([1usize, HAND_SIZE, HAND_SIZE, 3], roi.input(frame, HAND_SIZE)))?;
        let name = self.landmarks.inputs[0].name.clone();
        let outputs = self.landmarks.run(ort::inputs![name => tensor])?;
        // Outputs: screen landmarks (63), presence (1), handedness (1), world landmarks (63).
        let (_, raw) = outputs[0].try_extract_tensor::<f32>()?;
        let (_, presence) = outputs[1].try_extract_tensor::<f32>()?;
        let score = presence.first().copied().unwrap_or(0.0);
        if raw.len() < 63 || score < HAND_SCORE {
            return Ok(None);
        }
        let (w, h, side) = (frame.width as f32, frame.height as f32, HAND_SIZE as f32);
        let mut points = [Point::default(); 21];
        let mut pixels = [(0.0, 0.0); 21];
        for (i, xyz) in raw.chunks(3).take(21).enumerate() {
            let (x, y) = roi.point_at(xyz[0] / side, xyz[1] / side);
            pixels[i] = (x, y);
            points[i] = Point { x: x / w, y: y / h, z: xyz[2] / side * roi.size / w };
        }
        Ok(Some((Hand { points, score, aspect: w / h }, pixels)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palm(wrist: (f32, f32), middle: (f32, f32)) -> Detection {
        Detection { rect: [90.0, 90.0, 110.0, 110.0], keypoints: vec![wrist, (0.0, 0.0), middle], score: 0.9 }
    }

    #[test]
    fn crop_moves_towards_the_fingers() {
        // An upright palm box: the crop grows 2.6 times and moves up by half its height.
        let roi = palm_roi(&palm((100.0, 110.0), (100.0, 90.0)));
        assert!((roi.cx - 100.0).abs() < 1e-4 && (roi.cy - 90.0).abs() < 1e-4);
        assert!((roi.size - 52.0).abs() < 1e-4);
        // Pointing right, it moves right instead.
        let roi = palm_roi(&palm((90.0, 100.0), (110.0, 100.0)));
        assert!((roi.cx - 110.0).abs() < 1e-4 && (roi.cy - 100.0).abs() < 1e-4);
    }

    /// MediaPipe's own test photos (mediapipe-assets, Apache 2.0).
    pub fn photo(bytes: &[u8]) -> Frame {
        let image = image::load_from_memory(bytes).unwrap().to_rgb8();
        Frame { width: image.width() as usize, height: image.height() as usize, rgb: image.into_raw() }
    }

    #[test]
    fn real_hands_are_found_and_read() {
        use crate::gestures::pose::{pose, Pose};
        let cases: [(&[u8], &[Pose]); 5] = [
            (include_bytes!("../../tests/data/hands/pointing_up.jpg"), &[Pose::Point]),
            (include_bytes!("../../tests/data/hands/thumb_up.jpg"), &[Pose::ThumbUp]),
            (include_bytes!("../../tests/data/hands/victory.jpg"), &[Pose::Victory]),
            (include_bytes!("../../tests/data/hands/fist.jpg"), &[Pose::Fist]),
            (include_bytes!("../../tests/data/hands/right_hands.jpg"), &[Pose::Open, Pose::Open]),
        ];
        for (bytes, wanted) in cases {
            let frame = photo(bytes);
            let mut tracker = Tracker::new(2).unwrap();
            // The first frame finds the palms; the next ones follow the hands' own points.
            for _ in 0..3 {
                let hands = tracker.hands(&frame).unwrap();
                let poses: Vec<Pose> = hands.iter().map(|h| pose(h, false)).collect();
                assert_eq!(poses, wanted);
                assert!(hands.iter().all(|h| h.score > 0.9));
            }
        }
    }

    #[test]
    fn the_models_load_and_find_no_hand_in_black() {
        let mut tracker = Tracker::new(2).unwrap();
        let frame = Frame { width: 64, height: 36, rgb: vec![0; 64 * 36 * 3] };
        assert!(tracker.hands(&frame).unwrap().is_empty());
    }
}
