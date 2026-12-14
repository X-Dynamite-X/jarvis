//! What the arms are doing, from the body's points: one raised, both raised, or crossed.
//!
//! The frame is mirrored, so the user's right arm is the one on the right of the frame,
//! whatever the model calls it.

use super::body::{Body, Joint};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arms {
    Down,
    /// The user's right arm raised (the hand above the head).
    RightUp,
    LeftUp,
    BothUp,
    /// The forearms crossed in front of the chest.
    Crossed,
}

/// A point is used when the model is this sure it is in view.
const SEEN: f32 = 0.5;

/// What the arms of `body` are doing. `aspect` is the frame's width over its height, as
/// x and y are each 0..1 of their own side.
pub fn arms(body: &Body, aspect: f32) -> Arms {
    let j = &body.joints;
    let px = |p: Joint| (p.x * aspect, p.y);
    // (shoulder, wrist) of each side, the user's right first.
    let (mut right, mut left) = ((j[12], j[16]), (j[11], j[15]));
    if right.0.x < left.0.x {
        std::mem::swap(&mut right, &mut left);
    }
    if right.0.seen < SEEN || left.0.seen < SEEN {
        return Arms::Down;
    }
    let shoulders = (px(right.0).0 - px(left.0).0).abs();
    // Shoulders squeezed together or at the frame's bottom: the body is not really in view.
    if shoulders < 0.15 || right.0.y.max(left.0.y) > 0.9 {
        return Arms::Down;
    }
    let line = (right.0.y + left.0.y) / 2.0;
    // Raised: the wrist well above the shoulders, higher than the head's middle.
    let head = if j[0].seen >= SEEN { j[0].y } else { line - 0.5 * shoulders };
    let up = |(_, wrist): (Joint, Joint)| wrist.seen >= SEEN && wrist.y < head.min(line - 0.6 * shoulders);
    match (up(right), up(left)) {
        (true, true) => return Arms::BothUp,
        (true, false) => return Arms::RightUp,
        (false, true) => return Arms::LeftUp,
        _ => {}
    }
    // Crossed: both forearms level at chest height, pointing in from their elbows, and at
    // least one past the middle. Per forearm, not per side: with the arms crossed the model
    // often mixes up which wrist is which.
    let middle = (px(right.0).0 + px(left.0).0) / 2.0;
    let forearm = |(elbow, wrist): (Joint, Joint)| {
        let (e, w) = (px(elbow).0 - middle, px(wrist).0 - middle);
        let level = elbow.seen >= SEEN && wrist.seen >= SEEN && elbow.y > line && wrist.y > line && (wrist.y - elbow.y).abs() < 0.6 * shoulders;
        let inward = w.abs() < e.abs();
        let across = e * w < 0.0 && w.abs() > 0.1 * shoulders;
        (level && inward, across)
    };
    let (a, b) = (forearm((j[13], j[15])), forearm((j[14], j[16])));
    if a.0 && b.0 && (a.1 || b.1) {
        return Arms::Crossed;
    }
    Arms::Down
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A person in a 16:9 frame, shoulders 0.2 apart; the wrists (user's right first) go
    /// where asked.
    pub fn body(right_wrist: (f32, f32), left_wrist: (f32, f32)) -> Body {
        let mut joints = [Joint { x: 0.5, y: 0.9, seen: 0.9 }; 33];
        let at = |x: f32, y: f32| Joint { x, y, seen: 0.9 };
        joints[0] = at(0.5, 0.3); // nose
        joints[12] = at(0.4, 0.55); // the model's "right" shoulder, on the left of the mirror
        joints[11] = at(0.6, 0.55);
        joints[13] = at(0.68, 0.8); // elbows, out at the sides
        joints[14] = at(0.32, 0.8);
        joints[16] = at(left_wrist.0, left_wrist.1);
        joints[15] = at(right_wrist.0, right_wrist.1);
        Body { joints }
    }

    const ASPECT: f32 = 16.0 / 9.0;

    #[test]
    fn raised_arms() {
        assert_eq!(arms(&body((0.7, 0.1), (0.3, 0.9)), ASPECT), Arms::RightUp);
        assert_eq!(arms(&body((0.7, 0.9), (0.3, 0.1)), ASPECT), Arms::LeftUp);
        assert_eq!(arms(&body((0.7, 0.1), (0.3, 0.1)), ASPECT), Arms::BothUp);
        // A hand up in front of the face, below the nose, is gesturing, not raised.
        assert_eq!(arms(&body((0.55, 0.4), (0.3, 0.9)), ASPECT), Arms::Down);
    }

    #[test]
    fn crossed_arms() {
        assert_eq!(arms(&body((0.42, 0.8), (0.58, 0.8)), ASPECT), Arms::Crossed);
        // Hands resting apart are not crossed.
        assert_eq!(arms(&body((0.62, 0.8), (0.38, 0.8)), ASPECT), Arms::Down);
        // One wrist placed wrongly by the model (as with real crossed arms): still crossed.
        assert_eq!(arms(&body((0.42, 0.8), (0.36, 0.82)), ASPECT), Arms::Crossed);
        // Hands hanging down from the elbows are not.
        assert_eq!(arms(&body((0.66, 1.2), (0.34, 1.2)), ASPECT), Arms::Down);
    }

    #[test]
    fn a_body_half_out_of_view_means_nothing() {
        // Shoulders at the bottom edge, as when the camera sees only the head.
        let mut b = body((0.7, 0.1), (0.3, 0.1));
        b.joints[11].y = 0.95;
        assert_eq!(arms(&b, ASPECT), Arms::Down);
        let mut b = body((0.7, 0.1), (0.3, 0.1));
        b.joints[11].x = 0.42;
        assert_eq!(arms(&b, ASPECT), Arms::Down, "shoulders squeezed together");
    }

    #[test]
    fn shoulders_out_of_view_mean_nothing() {
        let mut b = body((0.7, 0.1), (0.3, 0.1));
        b.joints[11].seen = 0.1;
        assert_eq!(arms(&b, ASPECT), Arms::Down);
    }
}

