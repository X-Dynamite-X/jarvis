//! The body in a camera frame: MediaPipe's person detector finds the person, and its pose
//! landmark model (BlazePose full) gives 33 points: shoulders, elbows, wrists and more
//! (OpenCV Zoo's ONNX exports, Apache 2.0, built into the program).
//!
//! As with hands, a body found once is followed from its own points; the detector runs
//! again only when it is lost.

use ort::session::Session;
use ort::value::Tensor;

use super::camera::Frame;
use super::crop::{anchors, decode, upright, Detection, Letterbox, Roi};
use super::hands::session;

static PERSON_MODEL: &[u8] = include_bytes!("../../../models/body/person_detection_mediapipe_2023mar.onnx");
static POSE_MODEL: &[u8] = include_bytes!("../../../models/body/pose_estimation_mediapipe_2023mar.onnx");

const PERSON_SIZE: usize = 224;
const POSE_SIZE: usize = 256;
const PERSON_SCORE: f32 = 0.5;
const PERSON_OVERLAP: f32 = 0.3;
const POSE_SCORE: f32 = 0.5;
/// The model's 33 body points, then 6 of its own (33 the hips' centre, 34 a point at the
/// body's full size from it), each x, y, z, visibility, presence.
const POINTS: usize = 39;

/// A body point: x and y from 0 to 1 of the frame, and how surely it is seen (0..1).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Joint {
    pub x: f32,
    pub y: f32,
    pub seen: f32,
}

#[derive(Debug, Clone)]
pub struct Body {
    /// BlazePose's 33 points: 0 the nose, 11/12 the shoulders, 13/14 the elbows, 15/16 the
    /// wrists (the person's left first), 23/24 the hips.
    pub joints: [Joint; 33],
}

/// The pose model's crop, from the hips' centre and a point at the body's full size above
/// it (MediaPipe's pose detection to RoI: a square twice that distance, 1.25 times larger).
fn body_roi(hips: (f32, f32), full: (f32, f32)) -> Roi {
    let size = 2.0 * (full.0 - hips.0).hypot(full.1 - hips.1) * 1.25;
    Roi { cx: hips.0, cy: hips.1, size, angle: upright(hips, full) }
}

fn person_roi(person: &Detection) -> Roi {
    body_roi(person.keypoints[0], person.keypoints[1])
}

fn sigmoid(v: f32) -> f32 {
    1.0 / (1.0 + (-v.clamp(-100.0, 100.0)).exp())
}

pub struct BodyTracker {
    person: Session,
    pose: Session,
    anchors: Vec<(f32, f32)>,
    following: Option<Roi>,
}

impl BodyTracker {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            person: session(PERSON_MODEL)?,
            pose: session(POSE_MODEL)?,
            anchors: anchors(PERSON_SIZE, &[(8, 2), (16, 2), (32, 6)]),
            following: None,
        })
    }

    /// The body in `frame`, if there is one.
    pub fn body(&mut self, frame: &Frame) -> anyhow::Result<Option<Body>> {
        let roi = match self.following.take() {
            Some(roi) => roi,
            None => match self.people(frame)?.first() {
                Some(person) => person_roi(person),
                None => return Ok(None),
            },
        };
        let Some((body, next)) = self.landmarks(frame, roi)? else { return Ok(None) };
        self.following = Some(next);
        Ok(Some(body))
    }

    fn people(&mut self, frame: &Frame) -> anyhow::Result<Vec<Detection>> {
        let fit = Letterbox::new(frame, PERSON_SIZE);
        // This detector takes planes of -1..1.
        let input: Vec<f32> = fit.input(frame, true).into_iter().map(|v| v * 2.0 - 1.0).collect();
        let tensor = Tensor::from_array(([1usize, 3, PERSON_SIZE, PERSON_SIZE], input))?;
        let name = self.person.inputs[0].name.clone();
        let outputs = self.person.run(ort::inputs![name => tensor])?;
        let (_, first) = outputs[0].try_extract_tensor::<f32>()?;
        let (_, second) = outputs[1].try_extract_tensor::<f32>()?;
        let (boxes, scores) = if first.len() > second.len() { (first, second) } else { (second, first) };
        if boxes.len() != self.anchors.len() * 12 || scores.len() != self.anchors.len() {
            anyhow::bail!("the person model gave {} boxes and {} scores", boxes.len(), scores.len());
        }
        Ok(decode(boxes, scores, &self.anchors, fit, PERSON_SCORE, PERSON_OVERLAP))
    }

    /// The body in `roi` and the crop for the next frame; None when there is none.
    fn landmarks(&mut self, frame: &Frame, roi: Roi) -> anyhow::Result<Option<(Body, Roi)>> {
        let tensor = Tensor::from_array(([1usize, POSE_SIZE, POSE_SIZE, 3], roi.input(frame, POSE_SIZE)))?;
        let name = self.pose.inputs[0].name.clone();
        let outputs = self.pose.run(ort::inputs![name => tensor])?;
        // Outputs: landmarks (39 × 5), presence (1), mask, heatmap, world landmarks.
        let (_, raw) = outputs[0].try_extract_tensor::<f32>()?;
        let (_, presence) = outputs[1].try_extract_tensor::<f32>()?;
        if raw.len() < POINTS * 5 || presence.first().copied().unwrap_or(0.0) < POSE_SCORE {
            return Ok(None);
        }
        let side = POSE_SIZE as f32;
        let pixels: Vec<(f32, f32)> = raw.chunks(5).take(POINTS).map(|p| roi.point_at(p[0] / side, p[1] / side)).collect();
        let mut joints = [Joint::default(); 33];
        for (i, joint) in joints.iter_mut().enumerate() {
            let p = &raw[i * 5..i * 5 + 5];
            let (x, y) = pixels[i];
            *joint = Joint { x: x / frame.width as f32, y: y / frame.height as f32, seen: sigmoid(p[3]).min(sigmoid(p[4])) };
        }
        Ok(Some((Body { joints }, body_roi(pixels[33], pixels[34]))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_crop_stands_the_body_up() {
        let roi = body_roi((100.0, 200.0), (100.0, 120.0));
        assert_eq!((roi.cx, roi.cy), (100.0, 200.0));
        assert!((roi.size - 200.0).abs() < 1e-4 && roi.angle.abs() < 1e-6);
    }

    #[test]
    fn a_person_with_arms_out() {
        // MediaPipe's own test photo (mediapipe-assets, Apache 2.0).
        let image = image::load_from_memory(include_bytes!("../../tests/data/body/pose.jpg")).unwrap().to_rgb8();
        let frame = Frame { width: image.width() as usize, height: image.height() as usize, rgb: image.into_raw() };
        let mut tracker = BodyTracker::new().unwrap();
        for _ in 0..3 {
            let body = tracker.body(&frame).unwrap().expect("a person");
            let j = &body.joints;
            // Arms stretched out sideways: each wrist level with its shoulder, far out.
            for (shoulder, wrist) in [(11, 15), (12, 16)] {
                assert!(j[wrist].seen > 0.5, "wrist {wrist} seen {}", j[wrist].seen);
                assert!((j[wrist].y - j[shoulder].y).abs() < 0.1, "wrist {wrist} level: {:?} {:?}", j[wrist], j[shoulder]);
                assert!((j[wrist].x - j[shoulder].x).abs() > 0.15, "wrist {wrist} out");
            }
            assert!(j[0].y < j[11].y && j[0].y < j[12].y, "the nose above the shoulders");
        }
    }

    #[test]
    fn nobody_in_black() {
        let mut tracker = BodyTracker::new().unwrap();
        let frame = Frame { width: 64, height: 36, rgb: vec![0; 64 * 36 * 3] };
        assert!(tracker.body(&frame).unwrap().is_none());
    }
}
