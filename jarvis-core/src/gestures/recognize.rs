//! Gestures from hands and arms over time. Each frame gives the hands seen (at most two),
//! what the arms are doing, and the time; out come the commands to carry out. Nothing
//! here touches the camera or the screen, so every gesture is tested with made-up hands.
//!
//! Fixed gestures:
//! - Pinch (thumb + index) and move: drag the window; let go at the view's edge to snap it
//!   to that half (top: maximize). A short pinch clicks. Let go while the hand moves fast:
//!   the window is thrown (`throw`).
//! - Thumb on the middle fingertip, briefly: right click.
//! - Pointing: the mouse follows the fingertip.
//! - Two fingers (✌) moving up or down: scroll.
//! - Thumb, index and middle tips gathered, the hand moving up or down: the window grows
//!   or shrinks.
//! - Both fists held: pause (and again: resume).
//!
//! Gestures whose action is set in `[gestures]` (a `Slot` each): the open palm's swipes,
//! a fist then opening, ✌ held still, the open palm held still or turned in place like a
//! dial, three fingers swiped sideways, the thumb up or down, a thrown window, and the arms.

use std::collections::VecDeque;

use super::arms::Arms;
use super::filter::Smooth2;
use super::pose::{Pose, Seen};

/// A pinch held this long, or moved this far, is a drag rather than a click.
const CLICK_TIME: f32 = 0.35;
const DRAG_START: f32 = 0.03;
/// A hand missing for this long has let go.
const LOST: f32 = 0.3;
/// Let go of a drag this near the view's edge: snap.
const EDGE: f32 = 0.1;
/// A swipe: the palm moves this far within `SWIPE_TIME`, mostly along one axis.
const SWIPE_DISTANCE: f32 = 0.2;
const SWIPE_TIME: f32 = 0.45;
const THREE_DISTANCE: f32 = 0.15;
/// After a swipe or a fist opening, nothing more of the kind for this long.
const COOLDOWN: f32 = 1.0;
/// The fist must be held this long, and the hand must open within `FIST_OPEN` after.
const FIST_HOLD: f32 = 0.3;
const FIST_OPEN: f32 = 0.8;
/// Still poses: held this long without moving more than `STILL`.
const VICTORY_HOLD: f32 = 0.8;
const PALM_HOLD: f32 = 1.5;
const STILL: f32 = 0.04;
/// ✌ moving this far starts scrolling; each further `SCROLL_STEP` is one wheel click.
const SCROLL_START: f32 = 0.03;
const SCROLL_STEP: f32 = 0.025;
/// A thumb held up or down acts after `THUMB_FIRST`, then every `THUMB_REPEAT`.
const THUMB_FIRST: f32 = 0.3;
const THUMB_REPEAT: f32 = 0.35;
/// Gathered fingertips moved this far up or down start resizing; the window doubles for
/// each `RESIZE_DOUBLE` the hand moves up (and halves for each down).
const RESIZE_START: f32 = 0.03;
const RESIZE_DOUBLE: f32 = 0.25;
/// A held window let go while the hand moves this fast (frames a second, measured over the
/// last `THROW_SPAN` seconds) is thrown. Dragging a window across moves about 0.4.
const THROW_SPEED: f32 = 1.2;
const THROW_SPAN: f32 = 0.15;
/// An open palm turned this far (degrees) starts dialing: one step then, and one for each
/// further `DIAL_STEP` until the hand changes pose. The forearm swings as the hand turns,
/// so the palm may drift up to `DIAL_DRIFT` before that (25° swings it about 0.1); a hand
/// going further is moving, not dialing.
const DIAL_START: f32 = 25.0;
const DIAL_STEP: f32 = 15.0;
const DIAL_DRIFT: f32 = 0.15;
/// Both hands pinching hold the window like a picture on a tablet: pulling them apart grows
/// it, bringing them together shrinks it, and moving them both moves it. Both must pinch
/// this long first, at least `STRETCH_GAP` apart (closer, it is one hand seen twice).
const STRETCH_HOLD: f32 = 0.15;
const STRETCH_GAP: f32 = 0.1;
/// Both fists held this long pause or resume.
const PAUSE_HOLD: f32 = 1.0;
/// Arms held this long act; crossed arms a little longer.
const ARM_HOLD: f32 = 0.7;
const CROSSED_HOLD: f32 = 1.0;
/// The part of the camera's view the pointer uses: its edges are hard to reach.
pub const POINTER_BOX: (f32, f32) = (0.2, 0.8);

/// The gestures whose action is chosen in `[gestures]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    SwipeUp,
    SwipeDown,
    SwipeLeft,
    SwipeRight,
    FistOpen,
    VictoryHold,
    PalmHold,
    ThreeLeft,
    ThreeRight,
    ThumbUp,
    ThumbDown,
    ArmRight,
    ArmLeft,
    ArmsUp,
    ArmsCrossed,
    Throw,
    DialRight,
    DialLeft,
}

impl Slot {
    pub const ALL: [Slot; 18] = [
        Slot::SwipeUp, Slot::SwipeDown, Slot::SwipeLeft, Slot::SwipeRight, Slot::FistOpen, Slot::VictoryHold,
        Slot::PalmHold, Slot::ThreeLeft, Slot::ThreeRight, Slot::ThumbUp, Slot::ThumbDown, Slot::ArmRight,
        Slot::ArmLeft, Slot::ArmsUp, Slot::ArmsCrossed, Slot::Throw, Slot::DialRight, Slot::DialLeft,
    ];

    /// Its key in `[gestures]` and its default action.
    pub fn key(self) -> (&'static str, &'static str) {
        match self {
            Slot::SwipeUp => ("swipe_up", "maximize"),
            Slot::SwipeDown => ("swipe_down", "minimize"),
            Slot::SwipeLeft => ("swipe_left", "monitor_left"),
            Slot::SwipeRight => ("swipe_right", "monitor_right"),
            Slot::FistOpen => ("fist_open", "launcher"),
            Slot::VictoryHold => ("victory_hold", "fullscreen"),
            Slot::PalmHold => ("palm_hold", "show_desktop"),
            Slot::ThreeLeft => ("three_left", "prev_window"),
            Slot::ThreeRight => ("three_right", "next_window"),
            Slot::ThumbUp => ("thumb_up", "volume_up"),
            Slot::ThumbDown => ("thumb_down", "volume_down"),
            Slot::ArmRight => ("arm_right", "next_desktop"),
            Slot::ArmLeft => ("arm_left", "prev_desktop"),
            Slot::ArmsUp => ("arms_up", "windows"),
            Slot::ArmsCrossed => ("arms_crossed", "stop"),
            Slot::Throw => ("throw", "minimize"),
            Slot::DialRight => ("dial_right", "volume_up"),
            Slot::DialLeft => ("dial_left", "volume_down"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    DragStart,
    /// How far the hand moved since the last command, in frames (0..1).
    DragBy { dx: f32, dy: f32 },
    /// Let go; at the view's edge the window snaps there.
    DragEnd { edge: Option<Edge> },
    Click,
    RightClick,
    /// Wheel clicks: up when positive.
    Scroll { clicks: i32 },
    /// Where the pointer goes, 0..1 across the whole desktop.
    Pointer { x: f32, y: f32 },
    ResizeStart,
    /// The window's size as a multiple of its size at the start.
    Resize { scale: f32 },
    /// Held in both hands: its size as a multiple of its size at the start, and how far its
    /// middle moved since then (in frames, 0..1). Begun with `ResizeStart`.
    Stretch { scale: f32, dx: f32, dy: f32 },
    ResizeEnd,
    Pause,
    Resume,
    Gesture(Slot),
}

#[derive(Debug, Clone, Copy)]
struct Pinch {
    since: f32,
    from: (f32, f32),
    last: (f32, f32),
    dragging: bool,
}

/// An open palm watched as a dial: its angle and place when it began, and the angle the
/// steps so far stand for once dialing.
#[derive(Debug, Clone, Copy)]
struct Dial {
    from: f32,
    at: (f32, f32),
    dialled: Option<f32>,
}

/// The window in both hands: the gap between them and their middle when it began.
#[derive(Debug, Clone, Copy)]
struct Stretch {
    gap: f32,
    mid: (f32, f32),
}

/// A pose held in place: since when, and where it began.
#[derive(Debug, Clone, Copy)]
struct Hold {
    since: f32,
    at: (f32, f32),
    done: bool,
}

#[derive(Debug, Default)]
pub struct Recognizer {
    pinch: Option<Pinch>,
    /// When the pinching hand was last seen, and where it went lately (unsmoothed).
    pinch_seen: f32,
    pinch_trail: VecDeque<(f32, f32, f32)>,
    smooth: Smooth2,
    middle_since: Option<f32>,
    /// Recent palm positions (time, x, y) of the open hand, and of three fingers.
    trail: VecDeque<(f32, f32, f32)>,
    three_trail: VecDeque<(f32, f32, f32)>,
    swiped: Option<f32>,
    fist_since: Option<f32>,
    fist_ended: Option<f32>,
    fist_used: Option<f32>,
    victory: Option<Hold>,
    scrolled: f32,
    scrolling: bool,
    palm: Option<Hold>,
    dial: Option<Dial>,
    /// When the last dial step was.
    dialed: Option<f32>,
    thumb: Option<(Pose, f32, f32)>,
    pointing: bool,
    /// Where the gathered hand began (its height).
    gather_from: Option<f32>,
    resizing: bool,
    fists: Option<Hold>,
    paused: bool,
    arms: Option<(Arms, f32, bool)>,
    /// Since when both hands have pinched, before the stretch begins.
    both_since: Option<f32>,
    stretch: Option<Stretch>,
    /// When both hands were last seen pinching during the stretch.
    stretch_seen: f32,
    /// The left and right hand (as the camera sees them), each smoothed on its own.
    stretch_smooth: [Smooth2; 2],
    /// A pinch left over from the stretch: nothing until that hand lets go.
    pinch_spent: bool,
}

fn apart(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

fn middle_of(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
}

/// Keep the points of `trail` no older than `SWIPE_TIME`, with `(now, x, y)` added.
fn push_trail(trail: &mut VecDeque<(f32, f32, f32)>, now: f32, at: (f32, f32)) {
    trail.push_back((now, at.0, at.1));
    while trail.front().is_some_and(|&(t, _, _)| now - t > SWIPE_TIME) {
        trail.pop_front();
    }
}

/// How fast the trail went over its last `span` seconds (frames a second); 0 when it is
/// too short to tell.
fn speed(trail: &VecDeque<(f32, f32, f32)>, span: f32) -> f32 {
    let Some(&(t1, x1, y1)) = trail.back() else { return 0.0 };
    let Some(&(t0, x0, y0)) = trail.iter().find(|&&(t, _, _)| t1 - t <= span) else { return 0.0 };
    if t1 - t0 < 0.05 {
        return 0.0;
    }
    (x1 - x0).hypot(y1 - y0) / (t1 - t0)
}

/// An angle difference brought into -π..π.
fn wrapped(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    (angle + PI).rem_euclid(TAU) - PI
}

/// How far the trail went in x and y.
fn travel(trail: &VecDeque<(f32, f32, f32)>) -> (f32, f32) {
    match (trail.front(), trail.back()) {
        (Some(&(_, x0, y0)), Some(&(_, x1, y1))) => (x1 - x0, y1 - y0),
        _ => (0.0, 0.0),
    }
}

impl Recognizer {
    /// Whether the main hand was pinching, for the pose's hysteresis.
    pub fn pinching(&self) -> bool {
        self.pinch.is_some() || self.stretch.is_some()
    }

    /// Whether the window is held in both hands (the other hand's hysteresis too).
    pub fn stretching(&self) -> bool {
        self.stretch.is_some()
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Something is being dragged or resized: arm gestures wait.
    fn busy(&self) -> bool {
        self.pinch.is_some_and(|p| p.dragging) || self.resizing || self.stretch.is_some()
    }

    /// The commands for one frame at time `now` (seconds), with the hands seen (best
    /// first) and the arms (None when the body was not looked at this frame).
    pub fn feed(&mut self, now: f32, hands: &[Seen], arms: Option<Arms>) -> Vec<Command> {
        let mut out = vec![];
        let both = |pose: Pose| hands.len() >= 2 && hands[..2].iter().all(|h| h.pose == pose);
        self.fists(now, both(Pose::Fist).then(|| hands[0].palm), &mut out);
        if self.paused {
            return out;
        }
        if let Some(arms) = arms {
            self.arms(now, arms, &mut out);
        }
        // The window in both hands: nothing else until it is let go.
        if self.stretch(now, hands, &mut out) {
            return out;
        }
        let hand = if both(Pose::Fist) { None } else { hands.first().copied() };
        let with = |pose: Pose| hand.filter(|h| h.pose == pose);
        self.gather(with(Pose::Gather), &mut out);
        self.pinch(now, hand, &mut out);
        self.middle(now, hand.map(|h| h.pose), &mut out);
        self.dial(now, with(Pose::Open), &mut out);
        self.swipe(now, with(Pose::Open), &mut out);
        self.palm_hold(now, with(Pose::Open), &mut out);
        self.fist(now, hand.map(|h| h.pose), &mut out);
        self.victory(now, with(Pose::Victory), &mut out);
        self.three(now, with(Pose::Three), &mut out);
        self.thumb(now, hand.map(|h| h.pose), &mut out);
        self.point(now, with(Pose::Point), &mut out);
        out
    }

    fn fists(&mut self, now: f32, fists: Option<(f32, f32)>, out: &mut Vec<Command>) {
        let Some(at) = fists else {
            self.fists = None;
            return;
        };
        let hold = self.fists.get_or_insert(Hold { since: now, at, done: false });
        if !hold.done && now - hold.since >= PAUSE_HOLD {
            hold.done = true;
            self.paused = !self.paused;
            out.push(if self.paused { Command::Pause } else { Command::Resume });
            // Nothing half-done is left behind.
            if self.paused {
                self.pinch = None;
                if std::mem::take(&mut self.resizing) | self.stretch.take().is_some() {
                    out.push(Command::ResizeEnd);
                }
            }
        }
    }

    fn arms(&mut self, now: f32, arms: Arms, out: &mut Vec<Command>) {
        if arms == Arms::Down || self.busy() {
            self.arms = None;
            return;
        }
        let (kind, since, done) = self.arms.get_or_insert((arms, now, false));
        if *kind != arms {
            *kind = arms;
            *since = now;
            *done = false;
        }
        let hold = if arms == Arms::Crossed { CROSSED_HOLD } else { ARM_HOLD };
        if !*done && now - *since >= hold {
            *done = true;
            out.push(Command::Gesture(match arms {
                Arms::RightUp => Slot::ArmRight,
                Arms::LeftUp => Slot::ArmLeft,
                Arms::BothUp => Slot::ArmsUp,
                _ => Slot::ArmsCrossed,
            }));
        }
    }

    fn gather(&mut self, hand: Option<Seen>, out: &mut Vec<Command>) {
        let Some(hand) = hand else {
            self.gather_from = None;
            if std::mem::take(&mut self.resizing) {
                out.push(Command::ResizeEnd);
            }
            return;
        };
        // Up the frame is down in y: a hand moving up grows the window.
        let up = *self.gather_from.get_or_insert(hand.palm.1) - hand.palm.1;
        if !self.resizing && up.abs() > RESIZE_START {
            self.resizing = true;
            out.push(Command::ResizeStart);
        }
        if self.resizing {
            out.push(Command::Resize { scale: 2f32.powf(up / RESIZE_DOUBLE) });
        }
    }

    /// Both hands pinching: the window grows, shrinks and moves with them. True while the
    /// window is held so (the other gestures wait).
    fn stretch(&mut self, now: f32, hands: &[Seen], out: &mut Vec<Command>) -> bool {
        let pair = match hands {
            [a, b, ..] if a.pose == Pose::Pinch && b.pose == Pose::Pinch => {
                let (left, right) = if a.palm.0 <= b.palm.0 { (a.palm, b.palm) } else { (b.palm, a.palm) };
                (apart(left, right) > STRETCH_GAP).then_some((left, right))
            }
            _ => None,
        };
        let Some((left, right)) = pair else {
            self.both_since = None;
            if self.stretch.is_none() {
                return false;
            }
            // A hand lost, or its pinch missed, for a moment: still held.
            if now - self.stretch_seen < LOST {
                return true;
            }
            self.stretch = None;
            out.push(Command::ResizeEnd);
            // The hands opening and leaving are no swipe.
            self.swiped = Some(now);
            return false;
        };
        let begun = self.stretch.is_some();
        if !begun && now - *self.both_since.get_or_insert(now) < STRETCH_HOLD {
            return false;
        }
        if !begun {
            // A window one hand was dragging goes on in both, as a second finger on a tablet.
            if self.pinch.take().is_some_and(|p| p.dragging) {
                out.push(Command::DragEnd { edge: None });
            }
            self.stretch_smooth.iter_mut().for_each(Smooth2::reset);
            (self.dial, self.palm) = (None, None);
            self.trail.clear();
            self.pinch_spent = true;
            out.push(Command::ResizeStart);
        }
        self.stretch_seen = now;
        let left = self.stretch_smooth[0].filter(now, left);
        let right = self.stretch_smooth[1].filter(now, right);
        let (gap, mid) = (apart(left, right), middle_of(left, right));
        let from = *self.stretch.get_or_insert(Stretch { gap, mid });
        out.push(Command::Stretch { scale: gap / from.gap, dx: mid.0 - from.mid.0, dy: mid.1 - from.mid.1 });
        true
    }

    fn pinch(&mut self, now: f32, hand: Option<Seen>, out: &mut Vec<Command>) {
        // The pinch that held the window in both hands is spent: it neither clicks nor drags.
        if self.pinch_spent {
            if hand.is_some_and(|h| h.pose == Pose::Pinch) {
                return;
            }
            self.pinch_spent = false;
        }
        if let Some(hand) = hand.filter(|h| h.pose == Pose::Pinch) {
            self.pinch_seen = now;
            push_trail(&mut self.pinch_trail, now, hand.palm);
            let Some(pinch) = &mut self.pinch else {
                self.pinch_trail.clear();
                push_trail(&mut self.pinch_trail, now, hand.palm);
                self.smooth.reset();
                let at = self.smooth.filter(now, hand.palm);
                self.pinch = Some(Pinch { since: now, from: at, last: at, dragging: false });
                return;
            };
            let at = self.smooth.filter(now, hand.palm);
            if !pinch.dragging && (now - pinch.since > CLICK_TIME || apart(at, pinch.from) > DRAG_START) {
                pinch.dragging = true;
                pinch.last = pinch.from;
                out.push(Command::DragStart);
            }
            if pinch.dragging {
                let (dx, dy) = (at.0 - pinch.last.0, at.1 - pinch.last.1);
                pinch.last = at;
                if dx != 0.0 || dy != 0.0 {
                    out.push(Command::DragBy { dx, dy });
                }
            }
            return;
        }
        // A hand seen without the pinch let go at once; a hand lost may come back.
        if hand.is_none() && now - self.pinch_seen < LOST {
            return;
        }
        if let Some(pinch) = self.pinch.take() {
            // The hand that let go is mid-throw if it is still moving fast.
            if let Some(hand) = hand {
                push_trail(&mut self.pinch_trail, now, hand.palm);
            }
            if pinch.dragging && speed(&self.pinch_trail, THROW_SPAN) > THROW_SPEED {
                out.push(Command::DragEnd { edge: None });
                out.push(Command::Gesture(Slot::Throw));
                // The open hand flying on is no swipe.
                self.swiped = Some(now);
                return;
            }
            if pinch.dragging {
                let (x, y) = pinch.last;
                let edge = if y < EDGE {
                    Some(Edge::Top)
                } else if x < EDGE {
                    Some(Edge::Left)
                } else if x > 1.0 - EDGE {
                    Some(Edge::Right)
                } else {
                    None
                };
                out.push(Command::DragEnd { edge });
            } else if self.pinch_seen - pinch.since < CLICK_TIME {
                out.push(Command::Click);
            }
        }
    }

    fn middle(&mut self, now: f32, pose: Option<Pose>, out: &mut Vec<Command>) {
        if pose == Some(Pose::PinchMiddle) {
            self.middle_since.get_or_insert(now);
        } else if let Some(since) = self.middle_since.take() {
            if now - since < CLICK_TIME * 2.0 {
                out.push(Command::RightClick);
            }
        }
    }

    fn swipe(&mut self, now: f32, open: Option<Seen>, out: &mut Vec<Command>) {
        // A palm dialing swings sideways: that is no swipe.
        let dialing = self.dial.is_some_and(|d| d.dialled.is_some());
        let Some(hand) = open.filter(|_| !dialing) else {
            self.trail.clear();
            return;
        };
        push_trail(&mut self.trail, now, hand.palm);
        if self.swiped.is_some_and(|t| now - t < COOLDOWN) {
            return;
        }
        let (dx, dy) = travel(&self.trail);
        let slot = if dy.abs() > SWIPE_DISTANCE && dy.abs() > 2.0 * dx.abs() {
            if dy < 0.0 { Slot::SwipeUp } else { Slot::SwipeDown }
        } else if dx.abs() > SWIPE_DISTANCE && dx.abs() > 2.0 * dy.abs() {
            if dx < 0.0 { Slot::SwipeLeft } else { Slot::SwipeRight }
        } else {
            return;
        };
        out.push(Command::Gesture(slot));
        self.swiped = Some(now);
        self.trail.clear();
        // A swipe is not a hold.
        self.palm = None;
    }

    /// `hold` kept while the hand stays put, restarted when it moves; true when it has
    /// just been held `long` enough.
    fn held(hold: &mut Option<Hold>, now: f32, at: Option<(f32, f32)>, long: f32) -> bool {
        let Some(at) = at else {
            *hold = None;
            return false;
        };
        let h = hold.get_or_insert(Hold { since: now, at, done: false });
        if apart(at, h.at) > STILL {
            *h = Hold { since: now, at, done: false };
        }
        if !h.done && now - h.since >= long {
            h.done = true;
            return true;
        }
        false
    }

    /// An open palm turned in place, like a dial: steps clockwise or back.
    fn dial(&mut self, now: f32, open: Option<Seen>, out: &mut Vec<Command>) {
        let Some(hand) = open else {
            self.dial = None;
            return;
        };
        let dial = self.dial.get_or_insert(Dial { from: hand.turn, at: hand.palm, dialled: None });
        // A hand on the move is swiping, not dialing: start again where it is.
        if dial.dialled.is_none() && apart(hand.palm, dial.at) > DIAL_DRIFT {
            *dial = Dial { from: hand.turn, at: hand.palm, dialled: None };
            return;
        }
        let turned = wrapped(hand.turn - dial.from).to_degrees();
        let steps = match dial.dialled {
            None if turned.abs() > DIAL_START => {
                dial.dialled = Some(turned.signum() * DIAL_START);
                turned.signum() as i32
            }
            None => return,
            Some(dialled) => {
                let steps = ((turned - dialled) / DIAL_STEP).trunc();
                dial.dialled = Some(dialled + steps * DIAL_STEP);
                steps as i32
            }
        };
        // Dialing is not holding the palm still.
        self.palm = None;
        self.dialed = Some(now);
        let slot = if steps > 0 { Slot::DialRight } else { Slot::DialLeft };
        out.extend(std::iter::repeat_n(Command::Gesture(slot), steps.unsigned_abs() as usize));
    }

    fn palm_hold(&mut self, now: f32, open: Option<Seen>, out: &mut Vec<Command>) {
        // Right after a swipe, the fist opening or a dial the hand is still settling.
        let settling = [self.swiped, self.fist_used, self.dialed].iter().flatten().any(|&t| now - t < 2.0);
        if Self::held(&mut self.palm, now, open.map(|h| h.palm), PALM_HOLD) && !settling {
            out.push(Command::Gesture(Slot::PalmHold));
        }
    }

    fn fist(&mut self, now: f32, pose: Option<Pose>, out: &mut Vec<Command>) {
        match pose {
            Some(Pose::Fist) => {
                self.fist_since.get_or_insert(now);
                self.fist_ended = None;
            }
            Some(Pose::Open) => {
                if let Some(since) = self.fist_since.take() {
                    self.fist_ended = (now - since >= FIST_HOLD).then_some(now);
                }
                let fresh = self.fist_ended.is_some_and(|t| now - t <= FIST_OPEN);
                let rested = self.fist_used.is_none_or(|t| now - t >= COOLDOWN);
                if fresh && rested {
                    out.push(Command::Gesture(Slot::FistOpen));
                    self.fist_used = Some(now);
                    self.fist_ended = None;
                    // The hand just opened: its first move is not a swipe.
                    self.swiped = Some(now);
                }
            }
            // Fingers on their way from a fist to open pass through other poses.
            Some(_) | None => {
                if let Some(since) = self.fist_since.take() {
                    self.fist_ended = (now - since >= FIST_HOLD).then_some(now);
                }
                if self.fist_ended.is_some_and(|t| now - t > FIST_OPEN) {
                    self.fist_ended = None;
                }
            }
        }
    }

    /// ✌ moving up or down scrolls; held still it acts.
    fn victory(&mut self, now: f32, hand: Option<Seen>, out: &mut Vec<Command>) {
        let Some(hand) = hand else {
            self.victory = None;
            self.scrolling = false;
            self.scrolled = 0.0;
            return;
        };
        let start = *self.victory.get_or_insert(Hold { since: now, at: hand.palm, done: false });
        // Up the frame is down in y: a hand moving up scrolls up.
        let moved = start.at.1 - hand.palm.1;
        if !self.scrolling && moved.abs() > SCROLL_START {
            self.scrolling = true;
            self.scrolled = moved.signum() * SCROLL_START;
        }
        if self.scrolling {
            let clicks = ((moved - self.scrolled) / SCROLL_STEP).trunc();
            if clicks != 0.0 {
                self.scrolled += clicks * SCROLL_STEP;
                out.push(Command::Scroll { clicks: clicks as i32 });
            }
            return;
        }
        if Self::held(&mut self.victory, now, Some(hand.palm), VICTORY_HOLD) {
            out.push(Command::Gesture(Slot::VictoryHold));
        }
    }

    fn three(&mut self, now: f32, hand: Option<Seen>, out: &mut Vec<Command>) {
        let Some(hand) = hand else {
            self.three_trail.clear();
            return;
        };
        push_trail(&mut self.three_trail, now, hand.palm);
        let (dx, dy) = travel(&self.three_trail);
        if dx.abs() > THREE_DISTANCE && dx.abs() > 2.0 * dy.abs() {
            out.push(Command::Gesture(if dx < 0.0 { Slot::ThreeLeft } else { Slot::ThreeRight }));
            self.three_trail.clear();
        }
    }

    fn thumb(&mut self, now: f32, pose: Option<Pose>, out: &mut Vec<Command>) {
        let Some(pose) = pose.filter(|p| matches!(p, Pose::ThumbUp | Pose::ThumbDown)) else {
            self.thumb = None;
            return;
        };
        let (kind, since, next) = self.thumb.get_or_insert((pose, now, now + THUMB_FIRST));
        if *kind != pose {
            (*kind, *since, *next) = (pose, now, now + THUMB_FIRST);
        }
        if now >= *next {
            *next = now + THUMB_REPEAT;
            out.push(Command::Gesture(if pose == Pose::ThumbUp { Slot::ThumbUp } else { Slot::ThumbDown }));
        }
    }

    fn point(&mut self, now: f32, pointing: Option<Seen>, out: &mut Vec<Command>) {
        let Some(hand) = pointing else {
            self.pointing = false;
            return;
        };
        if !self.pointing {
            // Pointing again starts where the finger is, not where it was last time.
            self.smooth.reset();
            self.pointing = true;
        }
        let (low, high) = POINTER_BOX;
        let fit = |v: f32| ((v - low) / (high - low)).clamp(0.0, 1.0);
        let (x, y) = self.smooth.filter(now, (fit(hand.tip.0), fit(hand.tip.1)));
        out.push(Command::Pointer { x, y });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(pose: Pose, x: f32, y: f32) -> Seen {
        Seen { pose, palm: (x, y), tip: (x, y - 0.1), turn: 0.0 }
    }

    fn turned(degrees: f32) -> Seen {
        Seen { turn: degrees.to_radians(), ..at(Pose::Open, 0.5, 0.5) }
    }

    /// Feed `frames` 1/20 s apart from `start` (no body), all the commands that came out.
    fn run(r: &mut Recognizer, start: f32, frames: &[Vec<Seen>]) -> Vec<Command> {
        frames.iter().enumerate().flat_map(|(i, hands)| r.feed(start + i as f32 * 0.05, hands, None)).collect()
    }

    fn still(pose: Pose, frames: usize) -> Vec<Vec<Seen>> {
        vec![vec![at(pose, 0.5, 0.5)]; frames]
    }

    #[test]
    fn a_short_pinch_clicks() {
        let mut r = Recognizer::default();
        let mut frames = still(Pose::Pinch, 3);
        frames.push(vec![at(Pose::Open, 0.5, 0.5)]);
        assert_eq!(run(&mut r, 0.0, &frames), vec![Command::Click]);
    }

    #[test]
    fn pinch_and_move_drags() {
        let mut r = Recognizer::default();
        let frames: Vec<Vec<Seen>> = (0..12).map(|i| vec![at(Pose::Pinch, 0.5 + 0.02 * i as f32, 0.5)]).collect();
        let out = run(&mut r, 0.0, &frames);
        assert_eq!(out[0], Command::DragStart);
        let moved: f32 = out.iter().map(|c| if let Command::DragBy { dx, .. } = c { *dx } else { 0.0 }).sum();
        assert!(moved > 0.15 && moved <= 0.22, "most of the move, smoothed: {moved}");
        assert_eq!(r.feed(1.0, &[at(Pose::Open, 0.6, 0.5)], None), vec![Command::DragEnd { edge: None }]);
    }

    #[test]
    fn letting_go_at_the_edge_snaps() {
        let mut r = Recognizer::default();
        let frames: Vec<Vec<Seen>> = (0..30).map(|i| vec![at(Pose::Pinch, (0.5 + 0.03 * i as f32).min(0.97), 0.5)]).collect();
        run(&mut r, 0.0, &frames);
        assert_eq!(r.feed(2.0, &[at(Pose::Open, 0.97, 0.5)], None), vec![Command::DragEnd { edge: Some(Edge::Right) }]);
    }

    #[test]
    fn letting_go_mid_flight_throws() {
        let mut r = Recognizer::default();
        // A slow drag, then a flick: 0.06 a frame (1.2 a second) and faster.
        let mut frames: Vec<Vec<Seen>> = (0..10).map(|i| vec![at(Pose::Pinch, 0.4 + 0.01 * i as f32, 0.5)]).collect();
        frames.extend((1..4).map(|i| vec![at(Pose::Pinch, 0.49 + 0.07 * i as f32, 0.5)]));
        frames.push(vec![at(Pose::Open, 0.77, 0.5)]);
        let out = run(&mut r, 0.0, &frames);
        assert_eq!(out[out.len() - 2..], [Command::DragEnd { edge: None }, Command::Gesture(Slot::Throw)]);
        // The hand flying on, open, swipes nothing.
        let on: Vec<Vec<Seen>> = (0..5).map(|i| vec![at(Pose::Open, 0.8 + 0.05 * i as f32, 0.5)]).collect();
        assert!(run(&mut r, 0.75, &on).is_empty());
        // Let go slowly: a plain drop.
        let slow: Vec<Vec<Seen>> = (0..12).map(|i| vec![at(Pose::Pinch, 0.4 + 0.01 * i as f32, 0.5)]).collect();
        run(&mut r, 5.0, &slow);
        assert_eq!(r.feed(5.6, &[at(Pose::Open, 0.51, 0.5)], None), vec![Command::DragEnd { edge: None }]);
    }

    #[test]
    fn a_click_is_never_thrown() {
        let mut r = Recognizer::default();
        let mut frames = still(Pose::Pinch, 2);
        frames.push(vec![at(Pose::Open, 0.7, 0.5)]);
        assert_eq!(run(&mut r, 0.0, &frames), vec![Command::Click]);
    }

    #[test]
    fn turning_the_open_palm_dials() {
        let mut r = Recognizer::default();
        // 0° to 60° clockwise: one step past 25°, then 40° and 55°.
        let frames: Vec<Vec<Seen>> = (0..=12).map(|i| vec![turned(5.0 * i as f32)]).collect();
        assert_eq!(run(&mut r, 0.0, &frames), vec![Command::Gesture(Slot::DialRight); 3]);
        // Back to 20°: 40° back, two steps the other way.
        let back: Vec<Vec<Seen>> = (0..=8).map(|i| vec![turned(60.0 - 5.0 * i as f32)]).collect();
        assert_eq!(run(&mut r, 1.0, &back), vec![Command::Gesture(Slot::DialLeft); 2]);
        // Held still afterwards, it does not show the desktop at once.
        assert!(run(&mut r, 2.0, &vec![vec![turned(20.0)]; 10]).is_empty());
    }

    #[test]
    fn a_small_tilt_or_a_moving_hand_does_not_dial() {
        let mut r = Recognizer::default();
        let tilt: Vec<Vec<Seen>> = (0..=4).map(|i| vec![turned(5.0 * i as f32)]).collect();
        assert!(run(&mut r, 0.0, &tilt).is_empty());
        // A swipe tilts the hand too: it stays a swipe.
        let mut r = Recognizer::default();
        let swipe: Vec<Vec<Seen>> =
            (0..6).map(|i| vec![Seen { turn: (6.0 * i as f32).to_radians(), ..at(Pose::Open, 0.3 + 0.05 * i as f32, 0.5) }]).collect();
        assert_eq!(run(&mut r, 0.0, &swipe), vec![Command::Gesture(Slot::SwipeRight)]);
    }

    #[test]
    fn a_forearm_swinging_like_a_wiper_dials_without_swiping() {
        // The palm moves on an arc 0.25 from the elbow as the hand turns 0° to 60°.
        let mut r = Recognizer::default();
        let wiper: Vec<Vec<Seen>> = (0..=12)
            .map(|i| {
                let a = (5.0 * i as f32).to_radians();
                vec![Seen { turn: a, ..at(Pose::Open, 0.5 + 0.25 * a.sin(), 0.5 + 0.25 * (1.0 - a.cos())) }]
            })
            .collect();
        assert_eq!(run(&mut r, 0.0, &wiper), vec![Command::Gesture(Slot::DialRight); 3]);
    }

    #[test]
    fn a_hand_lost_for_a_moment_keeps_dragging() {
        let mut r = Recognizer::default();
        run(&mut r, 0.0, &still(Pose::Pinch, 10));
        assert!(r.feed(0.6, &[], None).is_empty());
        assert!(r.pinching());
        assert_eq!(r.feed(1.0, &[], None), vec![Command::DragEnd { edge: None }]);
    }

    #[test]
    fn middle_pinch_right_clicks() {
        let mut r = Recognizer::default();
        let mut frames = still(Pose::PinchMiddle, 3);
        frames.push(vec![at(Pose::Open, 0.5, 0.5)]);
        assert_eq!(run(&mut r, 0.0, &frames), vec![Command::RightClick]);
    }

    #[test]
    fn open_palm_swipes_four_ways() {
        let mut r = Recognizer::default();
        let line = |dx: f32, dy: f32| -> Vec<Vec<Seen>> {
            (0..6).map(|i| vec![at(Pose::Open, 0.5 + dx * i as f32, 0.5 + dy * i as f32)]).collect()
        };
        assert_eq!(run(&mut r, 0.0, &line(0.0, -0.05)), vec![Command::Gesture(Slot::SwipeUp)]);
        // Within the cooldown nothing.
        assert!(run(&mut r, 0.3, &line(0.0, 0.05)).is_empty());
        assert_eq!(run(&mut r, 2.0, &line(0.0, 0.05)), vec![Command::Gesture(Slot::SwipeDown)]);
        assert_eq!(run(&mut r, 4.0, &line(-0.05, 0.0)), vec![Command::Gesture(Slot::SwipeLeft)]);
        assert_eq!(run(&mut r, 6.0, &line(0.05, 0.0)), vec![Command::Gesture(Slot::SwipeRight)]);
        // Diagonal: neither.
        assert!(run(&mut r, 8.0, &line(0.05, 0.05)).is_empty());
    }

    #[test]
    fn a_slow_move_is_no_swipe() {
        let mut r = Recognizer::default();
        let slow: Vec<Vec<Seen>> = (0..30).map(|i| vec![at(Pose::Open, 0.5, 0.7 - 0.01 * i as f32)]).collect();
        assert!(run(&mut r, 0.0, &slow).is_empty());
    }

    #[test]
    fn fist_then_open() {
        let mut r = Recognizer::default();
        let mut frames = still(Pose::Fist, 8);
        frames.push(vec![at(Pose::Other, 0.5, 0.5)]);
        frames.push(vec![at(Pose::Open, 0.5, 0.5)]);
        assert_eq!(run(&mut r, 0.0, &frames), vec![Command::Gesture(Slot::FistOpen)]);
        // A quick fist (shorter than the hold) does nothing.
        let mut quick = still(Pose::Fist, 2);
        quick.push(vec![at(Pose::Open, 0.5, 0.5)]);
        assert!(run(&mut r, 5.0, &quick).is_empty());
    }

    #[test]
    fn opening_slowly_after_a_fist_does_nothing() {
        let mut r = Recognizer::default();
        let mut frames = still(Pose::Fist, 8);
        frames.extend(still(Pose::Other, 20));
        frames.push(vec![at(Pose::Open, 0.5, 0.5)]);
        assert!(run(&mut r, 0.0, &frames).is_empty());
    }

    #[test]
    fn victory_held_still_acts_once() {
        let mut r = Recognizer::default();
        assert_eq!(run(&mut r, 0.0, &still(Pose::Victory, 40)), vec![Command::Gesture(Slot::VictoryHold)]);
    }

    #[test]
    fn victory_moving_scrolls() {
        let mut r = Recognizer::default();
        let up: Vec<Vec<Seen>> = (0..10).map(|i| vec![at(Pose::Victory, 0.5, 0.5 - 0.015 * i as f32)]).collect();
        let out = run(&mut r, 0.0, &up);
        let clicks: i32 = out.iter().map(|c| if let Command::Scroll { clicks } = c { *clicks } else { panic!("{c:?}") }).sum();
        // 0.135 up: 0.03 to start, then 4 steps of 0.025.
        assert_eq!(clicks, 4);
        assert!(!out.contains(&Command::Gesture(Slot::VictoryHold)));
    }

    #[test]
    fn palm_held_still() {
        let mut r = Recognizer::default();
        assert_eq!(run(&mut r, 0.0, &still(Pose::Open, 40)), vec![Command::Gesture(Slot::PalmHold)]);
        // Right after the fist opened, the open hand held still does not count.
        let mut r = Recognizer::default();
        let mut frames = still(Pose::Fist, 8);
        frames.extend(still(Pose::Open, 40));
        assert_eq!(run(&mut r, 0.0, &frames), vec![Command::Gesture(Slot::FistOpen)]);
    }

    #[test]
    fn three_fingers_swiped() {
        let mut r = Recognizer::default();
        let left: Vec<Vec<Seen>> = (0..5).map(|i| vec![at(Pose::Three, 0.6 - 0.05 * i as f32, 0.5)]).collect();
        assert_eq!(run(&mut r, 0.0, &left), vec![Command::Gesture(Slot::ThreeLeft)]);
    }

    #[test]
    fn thumb_held_repeats() {
        let mut r = Recognizer::default();
        let out = run(&mut r, 0.0, &still(Pose::ThumbUp, 25));
        // About every 0.35 s from 0.3 s: three times in 1.2 s.
        assert_eq!(out, vec![Command::Gesture(Slot::ThumbUp); 3]);
    }

    #[test]
    fn pointing_moves_the_pointer_smoothly() {
        let mut r = Recognizer::default();
        let first = r.feed(0.0, &[Seen { pose: Pose::Point, palm: (0.5, 0.6), tip: (0.2, 0.2), turn: 0.0 }], None);
        assert_eq!(first, vec![Command::Pointer { x: 0.0, y: 0.0 }]);
        let next = r.feed(0.05, &[Seen { pose: Pose::Point, palm: (0.5, 0.6), tip: (0.8, 0.8), turn: 0.0 }], None);
        let Command::Pointer { x, y } = next[0] else { panic!("{next:?}") };
        assert!(x > 0.1 && x < 1.0 && (x - y).abs() < 1e-6, "on its way, smoothed: {x}");
    }

    #[test]
    fn gathered_fingers_resize() {
        let mut r = Recognizer::default();
        let up: Vec<Vec<Seen>> = (0..6).map(|i| vec![at(Pose::Gather, 0.5, 0.6 - 0.025 * i as f32)]).collect();
        let out = run(&mut r, 0.0, &up);
        assert_eq!(out[0], Command::ResizeStart);
        let Some(Command::Resize { scale }) = out.last() else { panic!("{out:?}") };
        assert!((scale - 2f32.powf(0.125 / RESIZE_DOUBLE)).abs() < 1e-4, "{scale}");
        // Letting go ends it; moving down shrinks.
        assert_eq!(r.feed(1.0, &[at(Pose::Open, 0.5, 0.5)], None), vec![Command::ResizeEnd]);
        let down: Vec<Vec<Seen>> = (0..6).map(|i| vec![at(Pose::Gather, 0.5, 0.4 + 0.025 * i as f32)]).collect();
        let Some(Command::Resize { scale }) = run(&mut r, 2.0, &down).last().copied() else { panic!() };
        assert!(scale < 1.0);
    }

    /// Both hands pinching, their palms at `left` and `right`.
    fn pinching(left: (f32, f32), right: (f32, f32)) -> Vec<Seen> {
        vec![at(Pose::Pinch, left.0, left.1), at(Pose::Pinch, right.0, right.1)]
    }

    /// The last stretch sent.
    fn last_stretch(out: &[Command]) -> (f32, f32, f32) {
        out.iter()
            .rev()
            .find_map(|c| if let Command::Stretch { scale, dx, dy } = *c { Some((scale, dx, dy)) } else { None })
            .expect("a stretch")
    }

    #[test]
    fn both_hands_pinching_stretch_the_window() {
        let mut r = Recognizer::default();
        // Pinch with both hands 0.2 apart, then pull them to 0.4 apart, then hold.
        let mut frames = vec![pinching((0.4, 0.5), (0.6, 0.5)); 5];
        frames.extend((1..=10).map(|i| pinching((0.4 - 0.01 * i as f32, 0.5), (0.6 + 0.01 * i as f32, 0.5))));
        frames.extend(vec![pinching((0.3, 0.5), (0.7, 0.5)); 20]);
        let out = run(&mut r, 0.0, &frames);
        assert_eq!(out.iter().filter(|c| **c == Command::ResizeStart).count(), 1);
        assert!(!out.iter().any(|c| matches!(c, Command::DragStart | Command::Click)));
        let (scale, dx, dy) = last_stretch(&out);
        assert!((scale - 2.0).abs() < 0.05, "twice as far apart, twice the size: {scale}");
        assert!(dx.abs() < 0.01 && dy.abs() < 0.01, "the middle stayed: {dx}, {dy}");
        // One hand lets go: the window is let go too, with no click and no swipe.
        let open = vec![at(Pose::Open, 0.3, 0.5), at(Pose::Pinch, 0.7, 0.5)];
        let after: Vec<Vec<Seen>> = (0..10).map(|i| vec![at(Pose::Open, 0.3 - 0.05 * i as f32, 0.5), at(Pose::Pinch, 0.7, 0.5)]).collect();
        let mut rest = vec![open];
        rest.extend(after);
        assert_eq!(run(&mut r, 5.0, &rest), vec![Command::ResizeEnd]);
    }

    #[test]
    fn moving_both_pinching_hands_moves_the_window() {
        let mut r = Recognizer::default();
        let mut frames = vec![pinching((0.4, 0.5), (0.6, 0.5)); 5];
        frames.extend((1..=10).map(|i| pinching((0.4 + 0.01 * i as f32, 0.5 - 0.005 * i as f32), (0.6 + 0.01 * i as f32, 0.5 - 0.005 * i as f32))));
        frames.extend(vec![pinching((0.5, 0.45), (0.7, 0.45)); 20]);
        let (scale, dx, dy) = last_stretch(&run(&mut r, 0.0, &frames));
        assert!((scale - 1.0).abs() < 0.02, "same gap, same size: {scale}");
        assert!((dx - 0.1).abs() < 0.01 && (dy + 0.05).abs() < 0.01, "moved with the hands: {dx}, {dy}");
    }

    #[test]
    fn a_dragged_window_goes_on_in_both_hands() {
        let mut r = Recognizer::default();
        // One hand drags…
        let drag: Vec<Vec<Seen>> = (0..10).map(|i| vec![at(Pose::Pinch, 0.4 + 0.01 * i as f32, 0.5)]).collect();
        let out = run(&mut r, 0.0, &drag);
        assert_eq!(out[0], Command::DragStart);
        // …the other hand pinches too: the drag ends where it is and the stretch begins.
        let out = run(&mut r, 0.5, &vec![pinching((0.49, 0.5), (0.75, 0.5)); 6]);
        assert_eq!(out.iter().filter(|c| matches!(c, Command::DragEnd { .. } | Command::ResizeStart)).copied().collect::<Vec<_>>(), [
            Command::DragEnd { edge: None },
            Command::ResizeStart
        ]);
        // Both let go: the hand still pinching after neither clicks nor drags again.
        let out = run(&mut r, 1.0, &vec![vec![at(Pose::Pinch, 0.5, 0.5)]; 20]);
        assert_eq!(out, vec![Command::ResizeEnd]);
        assert!(run(&mut r, 2.0, &[vec![at(Pose::Open, 0.5, 0.5)]]).is_empty());
        // A fresh pinch after that clicks as ever.
        let mut click = still(Pose::Pinch, 3);
        click.push(vec![at(Pose::Open, 0.5, 0.5)]);
        assert_eq!(run(&mut r, 3.0, &click), vec![Command::Click]);
    }

    #[test]
    fn a_passing_pinch_or_one_hand_seen_twice_is_no_stretch() {
        let mut r = Recognizer::default();
        // The second hand pinches for one frame only.
        let mut frames = vec![vec![at(Pose::Pinch, 0.4, 0.5), at(Pose::Open, 0.6, 0.5)]; 2];
        frames.push(pinching((0.4, 0.5), (0.6, 0.5)));
        frames.extend(vec![vec![at(Pose::Pinch, 0.4, 0.5), at(Pose::Open, 0.6, 0.5)]; 2]);
        assert!(!run(&mut r, 0.0, &frames).contains(&Command::ResizeStart));
        // Two pinches almost on top of each other: one hand found twice.
        let mut r = Recognizer::default();
        assert!(!run(&mut r, 0.0, &vec![pinching((0.5, 0.5), (0.55, 0.5)); 10]).contains(&Command::ResizeStart));
    }

    #[test]
    fn a_hand_missed_for_a_moment_keeps_the_stretch() {
        let mut r = Recognizer::default();
        run(&mut r, 0.0, &vec![pinching((0.4, 0.5), (0.6, 0.5)); 6]);
        // The other hand drops out for two frames.
        let out = run(&mut r, 0.3, &vec![vec![at(Pose::Pinch, 0.4, 0.5)]; 2]);
        assert!(out.is_empty(), "{out:?}");
        let out = run(&mut r, 0.4, &vec![pinching((0.4, 0.5), (0.6, 0.5)); 2]);
        assert!(out.iter().all(|c| matches!(c, Command::Stretch { .. })), "{out:?}");
    }

    #[test]
    fn two_fists_pause_and_resume() {
        let mut r = Recognizer::default();
        let fists = vec![vec![at(Pose::Fist, 0.3, 0.5), at(Pose::Fist, 0.7, 0.5)]; 22];
        assert_eq!(run(&mut r, 0.0, &fists), vec![Command::Pause]);
        assert!(r.paused());
        // Paused: a swipe does nothing.
        let up: Vec<Vec<Seen>> = (0..6).map(|i| vec![at(Pose::Open, 0.5, 0.7 - 0.05 * i as f32)]).collect();
        assert!(run(&mut r, 2.0, &up).is_empty());
        assert_eq!(run(&mut r, 4.0, &fists), vec![Command::Resume]);
    }

    #[test]
    fn arms_held_act_once() {
        let mut r = Recognizer::default();
        let out: Vec<Command> = (0..30).flat_map(|i| r.feed(i as f32 * 0.05, &[], Some(Arms::RightUp))).collect();
        assert_eq!(out, vec![Command::Gesture(Slot::ArmRight)]);
        // Crossed needs a longer hold.
        let out: Vec<Command> = (0..16).flat_map(|i| r.feed(2.0 + i as f32 * 0.05, &[], Some(Arms::Crossed))).collect();
        assert!(out.is_empty());
        assert_eq!(r.feed(3.1, &[], Some(Arms::Crossed)), vec![Command::Gesture(Slot::ArmsCrossed)]);
    }

    #[test]
    fn arms_wait_while_dragging() {
        let mut r = Recognizer::default();
        let drag: Vec<Vec<Seen>> = (0..10).map(|i| vec![at(Pose::Pinch, 0.5 + 0.02 * i as f32, 0.5)]).collect();
        run(&mut r, 0.0, &drag);
        let out: Vec<Command> = (0..30)
            .flat_map(|i| r.feed(0.5 + i as f32 * 0.05, &[at(Pose::Pinch, 0.68, 0.5)], Some(Arms::BothUp)))
            .collect();
        assert!(!out.iter().any(|c| matches!(c, Command::Gesture(_))), "{out:?}");
    }
}
