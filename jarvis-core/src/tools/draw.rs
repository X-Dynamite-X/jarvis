//! Draw on the screen: circles, boxes, arrows, lines and short notes over any app, to show
//! the user where to click. The overlay (`jarvis-desktop --overlay`) shows them from the
//! `draw` event; clicks go through them, and they go away by themselves.
//!
//! A mark is best aimed by the words on its target (`find`): the accessibility tree gives
//! the element's exact box, OCR the place of the words, and only then is the vision model
//! asked.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value};

use super::screen::{capture_to_file, locate_text, png_dimensions, vision_describe, CaptureTarget, CurrentModelFn, TempPng};
use super::ui::{element_box, parse_step};
use super::{arg_bool, arg_i64, arg_str, schema, Registry, Tool};
use crate::events::EventBus;
use crate::permissions::Risk;
use crate::point::x11::{monitors, Monitor};
use crate::providers::Catalog;

const SHAPES: &[&str] = &["circle", "box", "arrow", "line", "text"];
const COLORS: &[&str] = &["cyan", "red", "green", "yellow", "orange", "purple", "white"];
const MAX_MARKS: usize = 12;
const MAX_LABEL: usize = 120;
/// Room left around an element's box.
const MARGIN: i64 = 8;
/// The size of a mark whose target is only known as a point.
const AROUND_POINT: (i64, i64) = (110, 56);
/// The last drawing is off the screen before it is read.
const CLEARED: Duration = Duration::from_millis(120);

/// x, y, width, height on the desktop.
type Area = [i64; 4];

fn around((x, y): (i64, i64)) -> Area {
    let (width, height) = AROUND_POINT;
    [x - width / 2, y - height / 2, width, height]
}

/// The area a mark gives by itself: a corner and a size, or a point.
fn given_area(mark: &Value) -> Option<Area> {
    let side = |key: &str| (!mark[key].is_null()).then(|| arg_i64(mark, key, 0));
    let (x, y) = (side("x")?, side("y")?);
    Some(match (side("width"), side("height")) {
        (Some(width), Some(height)) if width > 0 && height > 0 => [x, y, width, height],
        _ if matches!(arg_str(mark, "shape").as_str(), "arrow" | "line" | "text") => [x, y, 0, 0],
        _ => around((x, y)),
    })
}

/// A mark as the overlay draws it.
fn drawn(mark: &Value, area: Area) -> Result<Value, String> {
    let shape = arg_str(mark, "shape");
    if !SHAPES.contains(&shape.as_str()) {
        return Err(format!("shape must be one of {}", SHAPES.join(", ")));
    }
    let label: String = arg_str(mark, "label").trim().chars().take(MAX_LABEL).collect();
    if shape == "text" && label.is_empty() {
        return Err("a text mark needs a label".into());
    }
    let color = arg_str(mark, "color");
    let color = if COLORS.contains(&color.as_str()) { color.as_str() } else { "cyan" };
    let [x, y, width, height] = area;
    let mut out = json!({"shape": shape, "x": x, "y": y, "width": width, "height": height, "label": label, "color": color});
    if !mark["x2"].is_null() && !mark["y2"].is_null() {
        out["x2"] = json!(arg_i64(mark, "x2", 0));
        out["y2"] = json!(arg_i64(mark, "y2", 0));
    } else if shape == "line" {
        return Err("a line needs x2 and y2".into());
    }
    Ok(out)
}

fn on_a_monitor(screens: &[Monitor], [x, y, width, height]: Area) -> bool {
    let (x, y) = ((x + width / 2) as i32, (y + height / 2) as i32);
    screens.iter().any(|m| m.contains(x, y))
}

/// Draws marks over the screen (the guide uses it too).
pub struct Pen {
    bus: Option<EventBus>,
    catalog: Arc<Catalog>,
    model: CurrentModelFn,
}

impl Pen {
    pub fn new(bus: Option<EventBus>, catalog: Arc<Catalog>, model: CurrentModelFn) -> Self {
        Self { bus, catalog, model }
    }

    fn publish(&self, event: Value) {
        if let Some(bus) = &self.bus {
            bus.publish("draw", event);
        }
    }

    pub async fn draw(&self, arguments: Value) -> Result<String, String> {
        self.publish(json!({"phase": "clear"}));
        let marks: Vec<Value> = arguments["marks"].as_array().into_iter().flatten().take(MAX_MARKS).cloned().collect();
        if marks.is_empty() {
            return if arg_bool(&arguments, "clear", false) { Ok("the drawing is gone".into()) } else { Err("marks is empty".into()) };
        }
        let screens = tokio::task::spawn_blocking(monitors).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        tokio::time::sleep(CLEARED).await;
        let (mut ready, mut missing) = (vec![], vec![]);
        for mark in &marks {
            let wanted = arg_str(mark, "find").trim().to_string();
            let area = if wanted.is_empty() { given_area(mark) } else { self.find(&wanted).await };
            match area {
                Some(area) if on_a_monitor(&screens, area) => ready.push(drawn(mark, area)?),
                Some(_) => missing.push("a place outside the screens".to_string()),
                None if wanted.is_empty() => return Err("a mark needs find, or x and y".into()),
                None => missing.push(crate::pyjson::repr(&wanted)),
            }
        }
        if ready.is_empty() {
            return Err(format!("nothing drawn: not found on the screen: {}", missing.join(", ")));
        }
        let seconds = arg_i64(&arguments, "seconds", 15).clamp(2, 120);
        let places: Vec<String> = ready
            .iter()
            .map(|m| format!("{} at {},{}", arg_str(m, "shape"), arg_i64(m, "x", 0), arg_i64(m, "y", 0)))
            .collect();
        self.publish(json!({"phase": "show", "marks": ready, "seconds": seconds}));
        let mut said = format!("drawn for {seconds} s: {}", places.join("; "));
        if !missing.is_empty() {
            said.push_str(&format!(". Not found: {}", missing.join(", ")));
        }
        Ok(said)
    }

    async fn find(&self, wanted: &str) -> Option<Area> {
        if let Some([x, y, width, height]) = element_box(wanted).await {
            return Some([x - MARGIN, y - MARGIN, width + 2 * MARGIN, height + 2 * MARGIN]);
        }
        let picture = TempPng::new("jarvis-draw");
        capture_to_file(picture.path(), &CaptureTarget::Full).await.ok()?;
        if let Some(point) = locate_text(picture.path(), wanted).await {
            return Some(around(point));
        }
        let bytes = std::fs::read(picture.path()).ok()?;
        let size = png_dimensions(&bytes)?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let model = self.model.clone();
        let answer = vision_describe(&self.catalog, || model(), &b64, &find_prompt(wanted), "").await.ok()?;
        seen_at(&parse_step(&answer).ok()?, size).map(around)
    }
}

fn find_prompt(wanted: &str) -> String {
    format!(
        "Find this on the screenshot: {wanted}\nAnswer with ONE JSON object and nothing else: \
         {{\"found\": true, \"x\": 0.5, \"y\": 0.5}}. x and y are the middle of it, as fractions from 0 to 1 of the \
         image width and height. If it is not visible answer {{\"found\": false}}."
    )
}

fn seen_at(answer: &Value, (width, height): (u32, u32)) -> Option<(i64, i64)> {
    let fraction = |key: &str| answer[key].as_f64().filter(|f| (0.0..=1.0).contains(f));
    if answer["found"] != true {
        return None;
    }
    Some(((fraction("x")? * f64::from(width)) as i64, (fraction("y")? * f64::from(height)) as i64))
}

pub fn register(registry: &mut Registry, catalog: Arc<Catalog>, model: CurrentModelFn) {
    let number = json!({"type": "integer"});
    let mark = json!({"type": "object", "required": ["shape"], "properties": {
        "shape": {"type": "string", "enum": SHAPES},
        "find": {"type": "string", "description": "the words written on the target, exactly as on the screen (a button's name); else a short description of it. Better than x and y"},
        "x": number, "y": number, "width": number, "height": number,
        "x2": number, "y2": number,
        "label": {"type": "string", "description": "a few words beside the mark"},
        "color": {"type": "string", "enum": COLORS}}});
    let pen = Arc::new(Pen::new(registry.bus.clone(), catalog, model));
    registry.add(
        Tool::new(
            "screen_draw",
            "Draw over the user's screen to show them something: circle the button to click, point an arrow, number the \
             steps. Use it when they ask where something is or how to do it themselves. Aim with find; or x,y in screen \
             pixels (the top left corner with width and height, else the middle; an arrow or line goes from x,y to x2,y2). \
             It replaces the last drawing, presses nothing, and goes away after seconds. clear removes it.",
            schema(
                json!({"marks": {"type": "array", "items": mark, "maxItems": MAX_MARKS},
                       "seconds": {"type": "integer", "default": 15}, "clear": {"type": "boolean"}}),
                &[],
            ),
            Risk::Safe,
            move |a| {
                let pen = pen.clone();
                async move { pen.draw(a).await }
            },
        )
        .with_summary(|a| {
            let names: Vec<String> = a["marks"].as_array().into_iter().flatten()
                .map(|m| [arg_str(m, "label"), arg_str(m, "find"), arg_str(m, "shape")].into_iter().find(|t| !t.is_empty()).unwrap_or_default())
                .collect();
            if names.is_empty() { "مسح الرسم عن الشاشة".into() } else { format!("رسم على الشاشة: {}", names.join("، ")) }
        })
        .tags(&["ui"])
        .private(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        assert_eq!(given_area(&json!({"shape": "box", "x": 5, "y": 6, "width": 70, "height": 20})), Some([5, 6, 70, 20]));
        assert_eq!(given_area(&json!({"shape": "circle", "x": 200, "y": 100})), Some([145, 72, 110, 56]));
        assert_eq!(given_area(&json!({"shape": "arrow", "x": 200, "y": 100})), Some([200, 100, 0, 0]));
        assert_eq!(given_area(&json!({"shape": "circle", "x": 200})), None);
        let screen = [Monitor { x: 0, y: 0, width: 1920, height: 1080 }];
        assert!(on_a_monitor(&screen, [145, 72, 110, 56]));
        assert!(!on_a_monitor(&screen, [2500, 72, 110, 56]));
    }

    #[test]
    fn marks() {
        let mark = drawn(&json!({"shape": "circle", "label": " هنا ", "color": "pink"}), [1, 2, 3, 4]).unwrap();
        assert_eq!((mark["label"].as_str(), mark["color"].as_str()), (Some("هنا"), Some("cyan")));
        assert!(drawn(&json!({"shape": "star"}), [0; 4]).is_err());
        assert!(drawn(&json!({"shape": "line"}), [0; 4]).is_err());
        assert!(drawn(&json!({"shape": "text"}), [0; 4]).is_err());
        assert_eq!(drawn(&json!({"shape": "arrow", "x2": 9, "y2": 8}), [0; 4]).unwrap()["x2"], 9);
    }

    #[test]
    fn what_the_model_saw() {
        assert_eq!(seen_at(&json!({"found": true, "x": 0.5, "y": 0.25}), (1920, 1080)), Some((960, 270)));
        assert_eq!(seen_at(&json!({"found": false, "x": 0.5, "y": 0.25}), (1920, 1080)), None);
        assert_eq!(seen_at(&json!({"found": true, "x": 960, "y": 270}), (1920, 1080)), None);
    }
}
