//! What one hand is doing in one frame: open, a fist, pinching, gathering three
//! fingertips, pointing, two or three fingers, a thumb up or down.
//!
//! A finger is read by its reach: how far its tip is from the wrist against how far its
//! middle joint is, in 3D (the model's depth included, the frame's width and height on the
//! same scale). Recorded hands gave 1.25–1.4 for a straight finger and 0.5–0.95 for a
//! folded one, whether it folds at the knuckle or the middle joint and whichever way the
//! hand faces. A finger pointing at the camera looks short; it still reads straight when it
//! does not bend. Distances between fingertips are measured against the palm (wrist to the
//! middle finger's base), so a hand near the camera and one far from it read the same. A
//! hand partly out of the frame has guessed fingers: it reads as `Other`.

use super::hands::{Hand, Point};

/// Thumb and index tips closer than this (in palms) start a pinch...
const PINCH_IN: f32 = 0.3;
/// ...and it lasts until they are this far apart, so it does not flicker at the edge.
const PINCH_OUT: f32 = 0.45;
/// Thumb on the index, the middle tip this close to both, the ring finger down: gathered.
const GATHER: f32 = 0.55;
/// A reach above this is a straight finger, below `FOLDED` a folded one.
const STRAIGHT: f32 = 1.15;
const FOLDED: f32 = 1.0;
/// A finger bending less than this (degrees) at its middle joint is straight, however
/// short it looks: it points at the camera.
const UNBENT: f32 = 15.0;
/// The middle finger reaching at least this far is touched by the thumb on purpose;
/// folded, the thumb just rests on it (that is pointing).
const MIDDLE_UP: f32 = 0.9;
/// A thumb sticks out when its tip is this far (in palms) from the index finger's base.
const THUMB_OUT: f32 = 0.6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pose {
    /// Four fingers straight.
    Open,
    Fist,
    /// Thumb and index tips together.
    Pinch,
    /// Thumb, index and middle tips together.
    Gather,
    /// Thumb and middle fingertips together, the index away.
    PinchMiddle,
    /// Only the index finger straight.
    Point,
    /// Index and middle straight (✌).
    Victory,
    /// Index, middle and ring straight.
    Three,
    /// A fist with the thumb up, or down.
    ThumbUp,
    ThumbDown,
    Other,
}

/// A hand reduced to what the gestures need.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seen {
    pub pose: Pose,
    /// The middle of the palm, steady whatever the fingers do (0..1 of the frame).
    pub palm: (f32, f32),
    /// The index fingertip.
    pub tip: (f32, f32),
    /// Which way the hand points (radians, from the wrist to the middle finger's knuckle):
    /// 0 straight up, growing as it turns clockwise, as the user sees it.
    pub turn: f32,
}

type V3 = [f32; 3];

fn minus(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn length(v: V3) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// The angle between two directions, in degrees.
fn angle(a: V3, b: V3) -> f32 {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    (dot / (length(a) * length(b)).max(1e-9)).clamp(-1.0, 1.0).acos().to_degrees()
}

/// The pose of `hand`; `was_pinching` keeps a pinch until the fingers clearly part.
pub fn pose(hand: &Hand, was_pinching: bool) -> Pose {
    let outside = |p: &Point| p.x < 0.0 || p.x > 1.0 || p.y < 0.0 || p.y > 1.0;
    if hand.points.iter().any(outside) {
        return Pose::Other;
    }
    // One scale for x, y and depth: x and z are in frame widths, y in frame heights.
    let p: Vec<V3> = hand.points.iter().map(|q| [q.x * hand.aspect, q.y, q.z * hand.aspect]).collect();
    let palm = length(minus(p[0], p[9])).max(1e-4);
    let apart = |a: usize, b: usize| (p[a][0] - p[b][0]).hypot(p[a][1] - p[b][1]) / palm;
    // Each finger, index to little: its knuckle, middle joint and tip.
    let fingers = [(5, 6, 8), (9, 10, 12), (13, 14, 16), (17, 18, 20)];
    let reach: Vec<f32> = fingers.iter().map(|&(_, joint, tip)| length(minus(p[tip], p[0])) / length(minus(p[joint], p[0])).max(1e-4)).collect();
    let bend = |&(base, joint, tip): &(usize, usize, usize)| angle(minus(p[joint], p[base]), minus(p[tip], p[joint]));
    let straight: Vec<bool> = fingers.iter().zip(&reach).map(|(f, &r)| r > STRAIGHT || (r > FOLDED && bend(f) < UNBENT)).collect();
    let folded: Vec<bool> = reach.iter().zip(&straight).map(|(&r, &s)| r < FOLDED && !s).collect();
    let (to_index, to_middle, index_middle) = (apart(4, 8), apart(4, 12), apart(8, 12));
    if folded.iter().all(|&f| f) {
        // A fist, its thumb over the index or out of it, pointing mostly up or down.
        let (dx, dy) = (p[4][0] - p[2][0], p[4][1] - p[2][1]);
        if apart(4, 5) > THUMB_OUT && dy.abs() > 1.5 * dx.abs() {
            return if dy < 0.0 { Pose::ThumbUp } else { Pose::ThumbDown };
        }
        return Pose::Fist;
    }
    let touching = if was_pinching { to_index < PINCH_OUT } else { to_index < PINCH_IN };
    if touching {
        // With the middle tip there too and the ring finger down, three tips gather; with
        // the ring finger up it is a pinch (an OK sign), the middle finger bent or not.
        let gathered = to_middle < GATHER && index_middle < GATHER && !straight[2];
        return if gathered { Pose::Gather } else { Pose::Pinch };
    }
    if straight[0] && to_middle < PINCH_IN && reach[1] > MIDDLE_UP && to_middle < 0.7 * to_index {
        return Pose::PinchMiddle;
    }
    let pattern = |wanted: [bool; 4]| (0..4).all(|i| if wanted[i] { straight[i] } else { folded[i] });
    if straight.iter().all(|&s| s) {
        Pose::Open
    } else if pattern([true, false, false, false]) {
        Pose::Point
    } else if pattern([true, true, false, false]) {
        Pose::Victory
    } else if pattern([true, true, true, false]) {
        Pose::Three
    } else {
        Pose::Other
    }
}

pub fn seen(hand: &Hand, was_pinching: bool) -> Seen {
    let p = &hand.points;
    let palm_points = [0, 5, 9, 13, 17];
    let n = palm_points.len() as f32;
    let palm = (palm_points.iter().map(|&i| p[i].x).sum::<f32>() / n, palm_points.iter().map(|&i| p[i].y).sum::<f32>() / n);
    // Up the frame is down in y; x on the same scale as y.
    let turn = ((p[9].x - p[0].x) * hand.aspect).atan2(p[0].y - p[9].y);
    Seen { pose: pose(hand, was_pinching), palm, tip: (p[8].x, p[8].y), turn }
}

/// The main hand's pose, changed only once a new pose has held for `FRAMES` frames in a
/// row: one odd frame (a finger guessed wrong) changes nothing.
#[derive(Debug, Default)]
pub struct Steady {
    pose: Option<Pose>,
    candidate: Option<Pose>,
    count: usize,
}

impl Steady {
    const FRAMES: usize = 3;

    pub fn feed(&mut self, pose: Option<Pose>) -> Option<Pose> {
        if pose == self.candidate {
            self.count += 1;
        } else {
            self.candidate = pose;
            self.count = 1;
        }
        if self.count >= Self::FRAMES {
            self.pose = self.candidate;
        }
        self.pose
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A right hand facing the camera, fingers up, palm 0.2 high, in a square frame.
    /// `straight` per finger from index to little (a curled finger folds back down); the
    /// thumb tip goes to `thumb`.
    pub fn hand(straight: [bool; 4], thumb: (f32, f32)) -> Hand {
        let mut points = [Point::default(); 21];
        let at = |x: f32, y: f32| Point { x, y, z: 0.0 };
        points[0] = at(0.5, 0.8);
        points[1] = at(0.44, 0.76);
        points[2] = at(0.40, 0.70);
        points[3] = at(0.38, 0.65);
        points[4] = at(thumb.0, thumb.1);
        for (finger, &up) in straight.iter().enumerate() {
            let x = 0.45 + 0.035 * finger as f32;
            let base = 1 + 4 * (finger + 1);
            points[base] = at(x, 0.6); // knuckle
            points[base + 1] = at(x, 0.52); // middle joint
            if up {
                points[base + 2] = at(x, 0.47);
                points[base + 3] = at(x, 0.42);
            } else {
                points[base + 2] = at(x + 0.005, 0.56);
                points[base + 3] = at(x + 0.01, 0.6);
            }
        }
        Hand { points, score: 1.0, aspect: 1.0 }
    }

    #[test]
    fn poses() {
        let away = (0.33, 0.62);
        assert_eq!(pose(&hand([true; 4], away), false), Pose::Open);
        assert_eq!(pose(&hand([false; 4], (0.45, 0.63)), false), Pose::Fist);
        assert_eq!(pose(&hand([true, false, false, false], away), false), Pose::Point);
        assert_eq!(pose(&hand([true, true, false, false], away), false), Pose::Victory);
        assert_eq!(pose(&hand([true, true, true, false], away), false), Pose::Three);
        assert_eq!(pose(&hand([false, true, false, true], away), false), Pose::Other);
    }

    #[test]
    fn a_finger_pointing_at_the_camera_is_still_straight() {
        // Seen end on, the index looks short in the picture; its depth shows it straight.
        let mut h = hand([true, false, false, false], (0.33, 0.62));
        h.points[6] = Point { x: 0.45, y: 0.57, z: -0.05 };
        h.points[7] = Point { x: 0.45, y: 0.56, z: -0.075 };
        h.points[8] = Point { x: 0.45, y: 0.55, z: -0.1 };
        assert_eq!(pose(&h, false), Pose::Point);
    }

    #[test]
    fn a_hand_partly_out_of_the_frame_reads_as_nothing() {
        let mut h = hand([true; 4], (0.33, 0.62));
        h.points[0].y = 1.02;
        assert_eq!(pose(&h, false), Pose::Other);
    }

    #[test]
    fn thumbs_up_and_down() {
        assert_eq!(pose(&hand([false; 4], (0.40, 0.45)), false), Pose::ThumbUp);
        assert_eq!(pose(&hand([false; 4], (0.40, 0.95)), false), Pose::ThumbDown);
        // Out to the side it is neither.
        assert_eq!(pose(&hand([false; 4], (0.20, 0.70)), false), Pose::Fist);
    }

    #[test]
    fn pinch_holds_until_the_fingers_part() {
        // An OK sign: the index bends to the thumb, the other fingers stay up.
        let mut pinching = hand([true, true, true, true], (0.44, 0.5));
        pinching.points[7] = Point { x: 0.445, y: 0.505, z: 0.0 };
        pinching.points[8] = Point { x: 0.44, y: 0.5, z: 0.0 };
        assert_eq!(pose(&pinching, false), Pose::Pinch);
        // 0.08 apart in a 0.2 palm: too far to start a pinch, close enough to keep one.
        pinching.points[4] = Point { x: 0.44, y: 0.58, z: 0.0 };
        assert_ne!(pose(&pinching, false), Pose::Pinch);
        assert_eq!(pose(&pinching, true), Pose::Pinch);
    }

    #[test]
    fn three_fingertips_gathered() {
        let mut h = hand([true, true, false, false], (0.47, 0.47));
        h.points[7] = Point { x: 0.455, y: 0.46, z: 0.0 };
        h.points[8] = Point { x: 0.46, y: 0.47, z: 0.0 };
        h.points[11] = Point { x: 0.478, y: 0.46, z: 0.0 };
        h.points[12] = Point { x: 0.475, y: 0.475, z: 0.0 };
        assert_eq!(pose(&h, false), Pose::Gather);
    }

    #[test]
    fn fingers_folded_at_the_knuckle_are_down() {
        // ✌ with the ring and little fingers folded at the knuckle: their middle joints
        // barely bend, but their tips come back to the palm.
        let mut h = hand([true, true, true, true], (0.33, 0.62));
        for base in [13, 17] {
            let x = h.points[base].x;
            h.points[base + 1] = Point { x, y: 0.66, z: -0.04 };
            h.points[base + 2] = Point { x, y: 0.7, z: -0.05 };
            h.points[base + 3] = Point { x, y: 0.73, z: -0.055 };
        }
        assert_eq!(pose(&h, false), Pose::Victory);
    }

    #[test]
    fn pinching_with_the_middle_finger_bent_too() {
        // How a recorded hand pinched: index and middle both bent to the thumb, the ring
        // and little fingers up. Their ring finger down instead gathers three tips.
        let mut h = hand([false, false, true, true], (0.46, 0.56));
        h.points[8] = Point { x: 0.455, y: 0.56, z: 0.0 };
        h.points[12] = Point { x: 0.47, y: 0.57, z: 0.0 };
        assert_eq!(pose(&h, false), Pose::Pinch);
        let mut h = hand([false, false, false, true], (0.46, 0.56));
        h.points[8] = Point { x: 0.455, y: 0.56, z: 0.0 };
        h.points[12] = Point { x: 0.47, y: 0.57, z: 0.0 };
        assert_eq!(pose(&h, false), Pose::Gather);
    }

    #[test]
    fn a_thumb_resting_on_the_folded_middle_finger_is_pointing() {
        let mut h = hand([true, false, false, false], (0.48, 0.6));
        h.points[12] = Point { x: 0.485, y: 0.6, z: 0.0 };
        assert_eq!(pose(&h, false), Pose::Point);
    }

    #[test]
    fn pinching_the_middle_finger() {
        // Thumb on the middle fingertip, index still up.
        let mut pinching = hand([true, true, true, true], (0.485, 0.43));
        pinching.points[12] = Point { x: 0.485, y: 0.44, z: 0.0 };
        pinching.points[8] = Point { x: 0.41, y: 0.38, z: 0.0 };
        assert_eq!(pose(&pinching, false), Pose::PinchMiddle);
    }

    #[test]
    fn a_fist_with_the_thumb_over_the_index_is_no_pinch() {
        let mut fist = hand([false; 4], (0.46, 0.6));
        fist.points[8] = Point { x: 0.46, y: 0.6, z: 0.0 };
        assert_eq!(pose(&fist, false), Pose::Fist);
    }

    #[test]
    fn steady_ignores_a_stray_frame() {
        let mut s = Steady::default();
        let seq = [Pose::Open, Pose::Open, Pose::Open, Pose::Fist, Pose::Open, Pose::Fist, Pose::Fist, Pose::Fist];
        let out: Vec<Option<Pose>> = seq.iter().map(|&p| s.feed(Some(p))).collect();
        assert_eq!(out[2], Some(Pose::Open));
        assert_eq!(out[4], Some(Pose::Open), "one fist frame changes nothing");
        assert_eq!(out[7], Some(Pose::Fist));
    }

    #[test]
    fn the_palm_centre_ignores_the_fingers() {
        let open = seen(&hand([true; 4], (0.33, 0.62)), false);
        let fist = seen(&hand([false; 4], (0.33, 0.62)), false);
        assert_eq!(open.palm, fist.palm);
        assert_eq!(open.tip, (0.45, 0.42));
        // Fingers up, a little to the left: the middle knuckle 0.015 left of the wrist, 0.2 up.
        assert!((open.turn - (-0.015f32).atan2(0.2)).abs() < 1e-5, "{}", open.turn);
    }
}
