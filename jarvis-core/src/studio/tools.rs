//! What Jarvis may do in the studio, by voice or in writing. Drawing takes minutes: the
//! tools start it and answer at once, and you are told when the picture is there.

use std::sync::Arc;

use image::{GrayImage, Luma};
use serde_json::{json, Value};

use super::models::Work;
use super::video::Movement;
use super::{FilmOrder, Job, Order, Place, Source, Studio, SHAPES, STYLES};
use crate::permissions::Risk;
use crate::tools::paths::{is_sensitive_path, resolve_path};
use crate::tools::{arg_bool, arg_str, schema, Assessment, Registry, Tool};

fn size_of(args: &Value) -> Option<u32> {
    args["size"].as_u64().and_then(|s| u32::try_from(s).ok())
}

fn started(job: &Job) -> String {
    let time = job.expected.map(|s| format!(" It took {:.0} minutes last time.", (s / 60.0).ceil())).unwrap_or_default();
    format!("started with {} (job {}).{time} The user is told when it is ready; do not wait for it and do not start it again.", job.model, job.id)
}

/// The picture meant: the newest, one by its id, or a file of the user's, brought in.
async fn picture_of(studio: &Studio, wanted: &str) -> Result<String, String> {
    let wanted = wanted.trim();
    if wanted.is_empty() || wanted == "latest" {
        return studio.library.all().into_iter().find(|p| p.video.is_none()).map(|p| p.id).ok_or_else(|| "the studio has no picture yet: give a path".into());
    }
    if let Some(picture) = studio.library.get(wanted) {
        return Ok(picture.id);
    }
    let path = resolve_path(wanted, true)?;
    let bytes = tokio::fs::read(&path).await.map_err(|e| e.to_string())?;
    studio.bring(bytes).await.map(|p| p.id)
}

/// `[left, top, right, bottom]` in percent of the picture, as a mask.
fn marked(area: &Value, width: u32, height: u32) -> Result<GrayImage, String> {
    let sides: Vec<f64> = area.as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
    let &[left, top, right, bottom] = sides.as_slice() else { return Err("area is [left, top, right, bottom] in percent".into()) };
    if !(0.0 <= left && left < right && right <= 100.0 && 0.0 <= top && top < bottom && bottom <= 100.0) {
        return Err("area must be inside 0 to 100 percent, left before right and top before bottom".into());
    }
    let inside = |at: u32, whole: u32, from: f64, to: f64| {
        let share = (f64::from(at) + 0.5) * 100.0 / f64::from(whole);
        from <= share && share <= to
    };
    Ok(GrayImage::from_fn(width, height, |x, y| Luma([if inside(x, width, left, right) && inside(y, height, top, bottom) { 255 } else { 0 }])))
}

async fn change(studio: &Arc<Studio>, args: &Value) -> Result<String, String> {
    let id = picture_of(studio, &arg_str(args, "picture")).await?;
    let picture = studio.library.get(&id).ok_or("the picture is gone")?;
    let place = if !args["area"].is_null() {
        Place::Marked(marked(&args["area"], picture.width, picture.height)?)
    } else if arg_bool(args, "whole", false) {
        Place::Whole
    } else {
        Place::Found
    };
    let order = Order {
        prompt: arg_str(args, "change"), model: arg_str(args, "model"), size: size_of(args),
        source: Some(Source { picture: id, place }), ..Default::default()
    };
    studio.start(order).map(|job| started(&job))
}

/// A clip takes very long: it is started only when the user knows that.
async fn clip(studio: &Arc<Studio>, args: &Value) -> Result<String, String> {
    let source = match arg_str(args, "picture").as_str() {
        "" => None,
        wanted => Some(Source { picture: picture_of(studio, wanted).await?, place: Place::Whole }),
    };
    let order = Order {
        prompt: arg_str(args, "prompt"), model: arg_str(args, "model"), size: size_of(args), shape: arg_str(args, "shape"),
        style: arg_str(args, "style"), source, video: true, seconds: args["seconds"].as_f64(), ..Default::default()
    };
    if arg_bool(args, "agreed", false) {
        return studio.start(order).map(|job| started(&job));
    }
    let time = match studio.estimate(order)? {
        Some(seconds) => format!("about {:.0} minutes", (seconds / 60.0).ceil()),
        None => "an unknown time, likely half an hour or more (no clip was made with this model yet)".into(),
    };
    Ok(format!("Not started. It would take {time}, and no picture can be drawn meanwhile. Tell the user and ask; after a yes call this again with agreed=true."))
}

const LARGEST_SOUND: u64 = 200 * 1024 * 1024;

async fn film(studio: &Arc<Studio>, args: &Value) -> Result<String, String> {
    let mut parts = vec![];
    for wanted in args["parts"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        parts.push(picture_of(studio, wanted).await?);
    }
    if parts.is_empty() {
        let newest = args["newest"].as_u64().unwrap_or(0) as usize;
        parts = studio.library.all().into_iter().take(newest).map(|p| p.id).collect();
        parts.reverse();
    }
    let sound = match arg_str(args, "sound").trim() {
        "" => None,
        path => {
            let path = resolve_path(path, true)?;
            if std::fs::metadata(&path).map_err(|e| e.to_string())?.len() > LARGEST_SOUND {
                return Err("the sound file is larger than 200 MB".into());
            }
            Some(tokio::fs::read(&path).await.map_err(|e| e.to_string())?)
        }
    };
    let order = FilmOrder {
        title: arg_str(args, "title"), parts, seconds: args["seconds"].as_f64(), movement: arg_str(args, "movement"),
        fade: arg_bool(args, "fade", true), shape: arg_str(args, "shape"), size: size_of(args), sound,
    };
    studio.start_film(order).map(|job| format!("started (job {}). The user is told when the film is ready; do not wait for it.", job.id))
}

fn status(studio: &Studio) -> String {
    let jobs = studio.jobs().into_iter().take(5).map(|job| {
        let counted = job.done.zip(job.total).map(|(done, total)| format!(" {done}/{total}")).unwrap_or_default();
        let file = job.picture.as_deref().and_then(|id| studio.library.video_file(id).or_else(|| studio.library.file(id))).map(|f| format!(" → {}", f.display())).unwrap_or_default();
        let error = if job.error.is_empty() { String::new() } else { format!(": {}", job.error) };
        format!("job {} [{}{}] {}{file}{error}", job.id, job.state, if job.state == "working" { format!(", {}{counted}", job.stage) } else { String::new() }, job.prompt)
    });
    let lines: Vec<String> = jobs.collect();
    if lines.is_empty() { "nothing was asked of the studio since Jarvis started".into() } else { lines.join("\n") }
}

fn list_models(studio: &Studio) -> String {
    let doing = |id: &str| {
        let does = |work, name: &'static str| studio.models.for_work(work).is_ok_and(|c| c.id == id).then_some(name);
        [does(Work::Create, "creates"), does(Work::Edit, "changes pictures"), does(Work::Video, "makes videos")].into_iter().flatten().collect::<Vec<_>>().join(" and ")
    };
    studio.models.all().iter().map(|card| {
        let now = doing(&card.id);
        let here = if studio.models.missing(card).is_empty() { "" } else { " (files missing)" };
        format!("{}{here}{}", card.name, if now.is_empty() { String::new() } else { format!(" — {now} now") })
    }).collect::<Vec<_>>().join("\n")
}

fn control(studio: &Studio, args: &Value) -> Result<String, String> {
    match arg_str(args, "action").as_str() {
        "status" => Ok(status(studio)),
        "cancel" => Ok(match studio.cancel(None) {
            0 => "nothing is being drawn".into(),
            n => format!("stopped {n}"),
        }),
        "open" => {
            studio.bus.publish("studio_open", json!({}));
            Ok("the studio is open in the dashboard (if the dashboard is open)".into())
        }
        "models" => Ok(list_models(studio)),
        "choose_model" => {
            let (work, does) = match arg_str(args, "work").as_str() {
                "edit" => (Work::Edit, "changes pictures"),
                "video" => (Work::Video, "makes videos"),
                _ => (Work::Create, "creates pictures"),
            };
            let card = studio.models.choose(work, &arg_str(args, "model"))?;
            Ok(format!("{} is now the model that {does}", card.name))
        }
        other => Err(format!("unknown action {other:?}")),
    }
}

/// A file with secrets is no picture to bring in without asking.
fn picture_risk(args: &Value) -> Assessment {
    let parts = args["parts"].as_array().into_iter().flatten();
    let secret = [&args["picture"], &args["sound"]].into_iter().chain(parts).filter_map(Value::as_str).map(str::trim)
        .any(|raw| !raw.is_empty() && is_sensitive_path(&crate::tools::paths::expand(raw)));
    Assessment::of(if secret { Risk::Dangerous } else { Risk::Safe })
}

pub fn register(studio: &Arc<Studio>, registry: &mut Registry) {
    let text = json!({"type": "string"});
    let names = |list: Vec<&str>| json!({"type": "string", "enum": list});
    let size = json!({"type": "integer", "description": "longer side in pixels; larger is much slower (default: the model's usual)"});
    let model = json!({"type": "string", "description": "only when the user names a model"});

    let s = studio.clone();
    registry.add(Tool::new("image_generate", "Draw a new picture from a description, on this computer. Takes minutes, in the background.",
        schema(json!({
            "prompt": {"type": "string", "description": "what to draw, with the details the user gave"},
            "style": names(STYLES.iter().map(|s| s.0).collect()), "shape": names(SHAPES.iter().map(|s| s.0).collect()),
            "size": size, "model": model,
        }), &["prompt"]), Risk::Safe, move |args| {
            let s = s.clone();
            async move {
                let order = Order {
                    prompt: arg_str(&args, "prompt"), model: arg_str(&args, "model"), size: size_of(&args),
                    shape: arg_str(&args, "shape"), style: arg_str(&args, "style"), ..Default::default()
                };
                s.start(order).map(|job| started(&job))
            }
        })
        .with_summary(|a| format!("رسم صورة: {}", arg_str(a, "prompt")))
        .tags(&["media"])
        .private());

    let s = studio.clone();
    registry.add(Tool::new("image_change", "Change something in a picture (replace, recolor, add or remove one thing) and leave the rest of it \
         exactly as it was; or, with whole=true, its style or background. The original is kept. Takes minutes, in the background.",
        schema(json!({
            "change": {"type": "string", "description": "the change, naming the thing and where it is, e.g. 'make the hat on the left red'"},
            "picture": {"type": "string", "description": "a studio picture's id or a file path (default: the newest studio picture)"},
            "area": {"type": "array", "items": {"type": "number"}, "description": "left, top, right, bottom in percent: only when the place is known exactly"},
            "whole": {"type": "boolean", "description": "the whole picture changes (style, background, light)"},
            "size": size, "model": model,
        }), &["change"]), Risk::Safe, move |args| {
            let s = s.clone();
            async move { change(&s, &args).await }
        })
        .with_assess(picture_risk)
        .with_summary(|a| format!("تعديل صورة: {}", arg_str(a, "change")))
        .tags(&["media"])
        .private());

    let s = studio.clone();
    registry.add(Tool::new("video_generate", "Make a short video clip from a description with a local video model. Very slow. Call it first \
         without agreed: it answers how long it would take, for the user to agree. For a film from pictures there already are, use film_make.",
        schema(json!({
            "prompt": {"type": "string", "description": "what is seen and how it moves, with the details the user gave"},
            "seconds": {"type": "number", "description": "how long it plays (default: the model's usual, a second or more)"},
            "picture": {"type": "string", "description": "the picture it begins with, a studio id or a file path: only when the user wants one, and not every model can"},
            "style": names(STYLES.iter().map(|s| s.0).collect()), "shape": names(SHAPES.iter().map(|s| s.0).collect()),
            "size": size, "model": model, "agreed": {"type": "boolean", "description": "the user was told the time and said yes"},
        }), &["prompt"]), Risk::Safe, move |args| {
            let s = s.clone();
            async move { clip(&s, &args).await }
        })
        .with_assess(picture_risk)
        .with_summary(|a| format!("إنشاء فيديو: {}", arg_str(a, "prompt")))
        .tags(&["media"])
        .private());

    let s = studio.clone();
    registry.add(Tool::new("film_make", "Join pictures and video clips into one film, with a moving camera, soft changes and a sound. Quick, needs \
         no model. Also the way to animate a photo: one part alone.",
        schema(json!({
            "parts": {"type": "array", "items": text, "description": "in order: studio ids (pictures or clips), paths of picture files, or 'latest'"},
            "newest": {"type": "integer", "description": "instead of parts: this many of the newest studio pictures, the oldest of them first"},
            "seconds": {"type": "number", "description": "how long each picture is shown, 1 to 30 (default 4)"},
            "movement": names(Movement::NAMES.to_vec()), "fade": {"type": "boolean", "description": "soft changes (default true)"},
            "shape": {"type": "string", "enum": SHAPES.iter().map(|s| s.0).collect::<Vec<_>>(), "description": "default: the first part's shape"}, "size": size,
            "sound": {"type": "string", "description": "path of a sound or music file"}, "title": text,
        }), &[]), Risk::Safe, move |args| {
            let s = s.clone();
            async move { film(&s, &args).await }
        })
        .with_assess(picture_risk)
        .with_summary(|a| format!("إنشاء فيلم {}", arg_str(a, "title")))
        .tags(&["media"])
        .private());

    let s = studio.clone();
    registry.add(Tool::new("studio", "The picture and video studio: what is being made and where the files are (status), stop it (cancel), show it (open), \
         list its models (models), or change the model that creates pictures, edits them or makes videos (choose_model).",
        schema(json!({
            "action": names(vec!["status", "cancel", "open", "models", "choose_model"]),
            "model": text, "work": names(vec!["create", "edit", "video"]),
        }), &["action"]), Risk::Safe, move |args| {
            let s = s.clone();
            async move { control(&s, &args) }
        })
        .with_summary(|a| format!("الاستوديو: {}", arg_str(a, "action")))
        .tags(&["media"])
        .private());
}
