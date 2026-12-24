//! What Jarvis may do in the studio, by voice or in writing. Drawing takes minutes: the
//! tools start it and answer at once, and you are told when the picture is there.

use std::sync::Arc;

use image::{GrayImage, Luma};
use serde_json::{json, Value};

use super::director::{Director, Project, State};
use super::models::{ModelCard, Models, Work};
use super::sound::{voices, MixOrder, SoundOrder, TrackOrder};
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
        path => Some(sound_file(&resolve_path(path, true)?).await?),
    };
    let order = FilmOrder {
        title: arg_str(args, "title"), parts, seconds: args["seconds"].as_f64(), lengths: vec![], movement: arg_str(args, "movement"),
        fade: arg_bool(args, "fade", true), shape: arg_str(args, "shape"), size: size_of(args), sound,
    };
    studio.start_film(order).map(|job| format!("started (job {}). The user is told when the film is ready; do not wait for it.", job.id))
}

/// The work a sound is, by its name.
fn sound_work(name: &str) -> Result<Work, String> {
    match name {
        "music" => Ok(Work::Music),
        "effect" => Ok(Work::Effect),
        "voice" => Ok(Work::Voice),
        other => Err(format!("unknown kind {other:?}: music, effect or voice")),
    }
}

fn sound(studio: &Arc<Studio>, args: &Value) -> Result<String, String> {
    let order = SoundOrder {
        lyrics: arg_str(args, "lyrics"), seconds: args["seconds"].as_f64(), model: arg_str(args, "model"), voice: arg_str(args, "voice"),
        ..SoundOrder::new(sound_work(&arg_str(args, "kind"))?, &arg_str(args, "prompt"))
    };
    studio.start_sound(order).map(|job| started(&job))
}

/// The video meant: the newest, or one by its id.
fn video_of(studio: &Studio, wanted: &str) -> Result<String, String> {
    let mut videos = studio.library.all().into_iter().filter(|p| p.video.is_some());
    let wanted = wanted.trim();
    if wanted.is_empty() || wanted == "latest" {
        return videos.next().map(|p| p.id).ok_or_else(|| "the studio has no video yet".into());
    }
    videos.find(|p| p.id == wanted).map(|p| p.id).ok_or_else(|| format!("the studio has no video {wanted:?}"))
}

/// The sound meant: the newest, one by its id, or a file of the user's, brought in.
async fn sound_of(studio: &Studio, wanted: &str) -> Result<String, String> {
    let wanted = wanted.trim();
    if wanted.is_empty() || wanted == "latest" {
        return studio.sounds.all().into_iter().next().map(|s| s.id).ok_or_else(|| "the studio has no sound yet: make one or give a path".into());
    }
    if let Some(sound) = studio.sounds.get(wanted) {
        return Ok(sound.id);
    }
    let path = resolve_path(wanted, true)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    studio.bring_sound(sound_file(&path).await?, &name).await.map(|s| s.id)
}

async fn sound_file(path: &std::path::Path) -> Result<Vec<u8>, String> {
    if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > LARGEST_SOUND {
        return Err("the sound file is larger than 200 MB".into());
    }
    tokio::fs::read(path).await.map_err(|e| e.to_string())
}

async fn video_sound(studio: &Arc<Studio>, args: &Value) -> Result<String, String> {
    let mut tracks = vec![];
    for track in args["tracks"].as_array().into_iter().flatten() {
        tracks.push(TrackOrder {
            sound: sound_of(studio, &arg_str(track, "sound")).await?, at: track["at"].as_f64().unwrap_or(0.0), volume: track["volume"].as_f64(),
            repeat: arg_bool(track, "repeat", false), fade: arg_bool(track, "fade", true),
        });
    }
    let order = MixOrder { video: video_of(studio, &arg_str(args, "video"))?, tracks, keep: arg_bool(args, "keep", true) };
    studio.start_mix(order).map(|job| format!("started (job {}). It takes seconds and makes a new video; the old one stays.", job.id))
}

fn status(studio: &Studio) -> String {
    let jobs = studio.jobs().into_iter().take(5).map(|job| {
        let counted = job.done.zip(job.total).map(|(done, total)| format!(" {done}/{total}")).unwrap_or_default();
        let shown = job.picture.as_deref().and_then(|id| studio.library.video_file(id).or_else(|| studio.library.file(id)));
        let file = shown.or_else(|| studio.sounds.file(job.sound.as_deref()?)).map(|f| format!(" → {}", f.display())).unwrap_or_default();
        let made = job.picture.as_ref().or(job.sound.as_ref()).map(|id| format!(" (id {id})")).unwrap_or_default();
        let error = if job.error.is_empty() { String::new() } else { format!(": {}", job.error) };
        format!("job {} [{}{}] {}{made}{file}{error}", job.id, job.state, if job.state == "working" { format!(", {}{counted}", job.stage) } else { String::new() }, job.prompt)
    });
    let lines: Vec<String> = jobs.collect();
    if lines.is_empty() { "nothing was asked of the studio since Jarvis started".into() } else { lines.join("\n") }
}

fn list_models(studio: &Studio) -> String {
    fn lines<C: ModelCard>(models: &Models<C>, works: &[(Work, &str)]) -> Vec<String> {
        models.all().iter().map(|card| {
            let now: Vec<&str> = works.iter().filter(|(work, _)| models.for_work(*work).is_ok_and(|c| c.id() == card.id())).map(|(_, does)| *does).collect();
            let here = if models.missing(card).is_empty() { "" } else { " (files missing)" };
            format!("{}{here}{}", card.name(), if now.is_empty() { String::new() } else { format!(" — {} now", now.join(" and ")) })
        }).collect()
    }
    let mut all = lines(&studio.models, &[(Work::Create, "creates"), (Work::Edit, "changes pictures"), (Work::Video, "makes videos")]);
    all.extend(lines(&studio.sound_models, &[(Work::Music, "makes music"), (Work::Effect, "makes sound effects")]));
    all.join("\n")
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
            let model = arg_str(args, "model");
            let picture = |work| studio.models.choose(work, &model).map(|card| card.name);
            let sound = |work| studio.sound_models.choose(work, &model).map(|card| card.name);
            let (name, does) = match arg_str(args, "work").as_str() {
                "edit" => (picture(Work::Edit)?, "changes pictures"),
                "video" => (picture(Work::Video)?, "makes videos"),
                "music" => (sound(Work::Music)?, "makes music"),
                "effect" => (sound(Work::Effect)?, "makes sound effects"),
                _ => (picture(Work::Create)?, "creates pictures"),
            };
            Ok(format!("{name} is now the model that {does}"))
        }
        other => Err(format!("unknown action {other:?}")),
    }
}

/// A file with secrets is no picture or sound to bring in without asking.
fn picture_risk(args: &Value) -> Assessment {
    let parts = args["parts"].as_array().into_iter().flatten();
    let tracks = args["tracks"].as_array().into_iter().flatten().map(|track| &track["sound"]);
    let secret = [&args["picture"], &args["sound"]].into_iter().chain(parts).chain(tracks).filter_map(Value::as_str).map(str::trim)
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
    registry.add(Tool::new("film_make", "Join pictures and video clips that ALREADY exist into one film, with a moving camera, soft changes and a sound. \
         It draws nothing new: for a film the user describes in words, use film_direct. Also the way to animate a photo: one part alone.",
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
    let readers: Vec<String> = voices().iter().filter_map(|v| v["id"].as_str().map(String::from)).collect();
    registry.add(Tool::new("sound_make", "Make a sound on this computer: music or a song, a sound effect, or a text read aloud (narration). \
         Takes a minute or two, in the background. To put it on a video, use video_sound when it is ready.",
        schema(json!({
            "kind": names(vec!["music", "effect", "voice"]),
            "prompt": {"type": "string", "description": "music: style, instruments, mood, and who sings; effect: what is heard; voice: the exact text to read"},
            "lyrics": {"type": "string", "description": "music only: the words to sing, with lines [Verse] and [Chorus]; leave out for music without singing"},
            "seconds": {"type": "number", "description": "music or effect: how long (default 30 for music, 5 for an effect)"},
            "voice": {"type": "string", "enum": readers, "description": "voice only: who reads, when the user wants another voice than Jarvis's"},
            "model": model,
        }), &["kind", "prompt"]), Risk::Safe, move |args| {
            let s = s.clone();
            async move { sound(&s, &args) }
        })
        .with_summary(|a| format!("إنشاء صوت: {}", arg_str(a, "prompt")))
        .tags(&["media"])
        .private());

    let s = studio.clone();
    registry.add(Tool::new("video_sound", "Put sounds on a video of the studio: music, effects and narration together, each at its time. Music goes \
         quiet under speech by itself. Quick; the video's picture is not changed and the old video stays.",
        schema(json!({
            "video": {"type": "string", "description": "the video's studio id (default: the newest video)"},
            "tracks": {"type": "array", "items": {"type": "object", "properties": {
                "sound": {"type": "string", "description": "a studio sound's id, a path of a sound file, or 'latest'"},
                "at": {"type": "number", "description": "the second of the video it begins at (default 0)"},
                "volume": {"type": "number", "description": "1 = as it is (default: quieter for music)"},
                "repeat": {"type": "boolean", "description": "again and again to the video's end"},
                "fade": {"type": "boolean", "description": "soft beginning and end (default true)"},
            }, "required": ["sound"]}},
            "keep": {"type": "boolean", "description": "keep the sound the video already has (default true)"},
        }), &["tracks"]), Risk::Safe, move |args| {
            let s = s.clone();
            async move { video_sound(&s, &args).await }
        })
        .with_assess(picture_risk)
        .with_summary(|_| "إضافة صوت إلى فيديو".into())
        .tags(&["media"])
        .private());

    let s = studio.clone();
    registry.add(Tool::new("studio", "The picture, video and sound studio: what is being made and where the files are (status), stop it (cancel), show it (open), \
         list its models (models), or change the model that creates pictures, edits them, or makes videos, music or sound effects (choose_model).",
        schema(json!({
            "action": names(vec!["status", "cancel", "open", "models", "choose_model"]),
            "model": text, "work": names(vec!["create", "edit", "video", "music", "effect"]),
        }), &["action"]), Risk::Safe, move |args| {
            let s = s.clone();
            async move { control(&s, &args) }
        })
        .with_summary(|a| format!("الاستوديو: {}", arg_str(a, "action")))
        .tags(&["media"])
        .private());
}

fn minutes(project: &Project) -> String {
    let about = format!("about {:.0} minutes", (project.expected / 60.0).ceil());
    if project.sure { about } else { format!("{about}, a guess: not all of it was made here before") }
}

/// A project as Jarvis tells of it.
fn told(project: &Project) -> String {
    let shots = project.shots.iter().enumerate().map(|(i, shot)| {
        let made = match (&shot.clip, &shot.picture) {
            (Some(_), _) => " [clip made]",
            (None, Some(_)) => " [picture made]",
            _ => "",
        };
        let said = if shot.say.is_empty() { String::new() } else { format!(" Narrator: \u{ab}{}\u{bb}", shot.say) };
        let doubt = if shot.doubt.is_empty() { String::new() } else { format!(" (problem: {})", shot.doubt) };
        let unseen = if shot.unseen { " (no model could check it; the user should look)" } else { "" };
        format!("{}. {} {:.0}s{made}{said}{doubt}{unseen}", i + 1, shot.scene, shot.seconds)
    });
    let mut lines = vec![format!("film {} \u{ab}{}\u{bb}: {}", project.id, project.title, json!(project.state).as_str().unwrap_or_default())];
    lines.extend(project.quick.then(|| "quick: a camera moves over still pictures, nothing in them really moves".to_string()));
    lines.extend((!project.step.is_empty()).then(|| format!("now: {}", project.step)));
    lines.extend((!project.error.is_empty()).then(|| format!("problem: {}", project.error)));
    lines.extend((project.state != State::Done).then(|| format!("left: {}", minutes(project))));
    lines.extend(shots);
    lines.extend((!project.music.is_empty()).then(|| format!("music: {}", project.music)));
    lines.extend(project.result.as_ref().map(|id| format!("the finished film: studio id {id}")));
    lines.join("\n")
}

async fn direct(director: &Arc<Director>, args: &Value) -> Result<String, String> {
    let (id, wish) = (arg_str(args, "project"), arg_str(args, "wish"));
    let ask = "\nNothing was made yet. Tell the user the shots in short and the time, and ask. After a yes call this with action=start; for changes action=revise.";
    match arg_str(args, "action").as_str() {
        "plan" => director.plan(&wish, arg_bool(args, "quick", false)).await.map(|p| told(&p) + ask),
        "revise" => director.revise(&id, &wish).await.map(|p| told(&p) + ask),
        "start" => director.start(&id).map(|p| format!(
            "started; it takes {}. Jarvis makes every shot, checks it and puts the film together by itself, and the user is told when it is ready. Do not wait for it.", minutes(&p))),
        "stop" => director.stop(&id).map(|_| "stopped; action=start goes on from there".into()),
        "redo" => {
            let shot = args["shot"].as_u64().and_then(|s| usize::try_from(s).ok()).ok_or("which shot? give its number")?;
            let project = director.redo(&id, shot, &wish).await?;
            Ok(format!("shot {shot} will be made anew: \u{ab}{}\u{bb}. It takes {}. Ask the user, then action=start.", project.shots[shot - 1].scene, minutes(&project)))
        }
        "status" => director.get(&id).map(|p| told(&p)),
        other => Err(format!("unknown action {other:?}")),
    }
}

pub fn register_director(director: &Arc<Director>, registry: &mut Registry) {
    let d = director.clone();
    registry.add(Tool::new("film_direct", "Make a film the user describes in words, all by itself: plans the shots, draws and animates them, checks each, adds narration, \
         effects and music, and puts all together. For every new film or video with a story, several shots, or sound. First action=plan (nothing is made), then the \
         user's yes, then action=start. It works in the background, from minutes to hours.",
        schema(json!({
            "action": {"type": "string", "enum": ["plan", "revise", "start", "status", "stop", "redo"], "description": "redo makes one shot anew"},
            "wish": {"type": "string", "description": "plan: the user's whole request copied word for word, with its number of shots, its length and what it does not want; revise and redo: what should change"},
            "quick": {"type": "boolean", "description": "plan: pictures with a moving camera instead of clips that really move; true only when the user says quick, otherwise leave out"},
            "project": {"type": "string", "description": "the film's id (default: the newest)"},
            "shot": {"type": "integer", "description": "redo: the shot's number"},
        }), &["action"]), Risk::Safe, move |args| {
            let d = d.clone();
            async move { direct(&d, &args).await }
        })
        .with_summary(|a| format!("مخرج الاستوديو: {} {}", arg_str(a, "action"), arg_str(a, "wish")))
        .tags(&["media"])
        .private());
}
