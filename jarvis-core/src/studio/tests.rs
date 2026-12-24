use std::collections::BTreeMap;
use std::path::Path;

use image::{Luma, Rgb};

use super::*;

/// A stand-in for `sd-server`: draws one color, or paints a red square on the picture it is
/// given; "crash" ends it, "slow" never finishes, "bad" fails. It writes its starts down.
const FAKE: &str = r#"#!/usr/bin/env python3
import base64, json, os, struct, subprocess, sys, zlib
from http.server import BaseHTTPRequestHandler, HTTPServer
args = sys.argv[1:]
key = open(args[args.index("--api-key-file") + 1]).read()
with open("starts.txt", "a") as f:
    f.write(args[args.index("--diffusion-model") + 1] + " " + os.environ.get("GGML_VK_MAX_NODES_PER_SUBMIT", "-") + "\n")
jobs = {}
def png(w, h, red):
    rows = b"".join(b"\0" + b"".join(bytes((255, 0, 0)) if red and 64 <= x < 128 and 64 <= y < 128 else bytes((10, 120, 200)) for x in range(w)) for y in range(h))
    part = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    return b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + part(b"IDAT", zlib.compress(rows)) + part(b"IEND", b"")
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def say(self, data, code=200):
        body = json.dumps(data).encode()
        self.send_response(code); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def allowed(self):
        ok = self.headers.get("Authorization") == "Bearer " + key
        if not ok: self.say({"error": "key"}, 401)
        return ok
    def do_GET(self):
        if not self.allowed(): return
        if self.path.endswith("/models/status"): return self.say({"status": "configured"})
        o = jobs[self.path.rsplit("/", 1)[1]]
        if "slow" in o["prompt"]: return self.say({"status": "generating", "progress": {"stage": "sampling", "completed": 1, "total": 4}})
        if "bad" in o["prompt"]: return self.say({"status": "failed", "error": {"message": "no luck"}})
        if "video_frames" in o:
            size, first = "%dx%d" % (o["width"], o["height"]), "red" if o.get("init_image") else "blue"
            clip = subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "color=%s:s=%s:r=%d" % (first, size, o["fps"]),
                                   "-frames:v", str(o["video_frames"]), "-f", "webm", "-"], capture_output=True).stdout
            return self.say({"status": "completed", "result": {"b64_json": base64.b64encode(clip).decode(), "fps": o["fps"]}})
        data = base64.b64encode(png(o["width"], o["height"], bool(o.get("ref_images")))).decode()
        self.say({"status": "completed", "result": {"images": [{"b64_json": data}]}})
    def do_POST(self):
        if not self.allowed(): return
        o = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if "crash" in o["prompt"]:
            print("[E] out of memory", flush=True); os._exit(1)
        jobs["j%d" % len(jobs)] = o
        self.say({"id": "j%d" % (len(jobs) - 1)}, 202)
HTTPServer(("127.0.0.1", int(args[args.index("--listen-port") + 1])), H).serve_forever()
"#;

/// Settings whose studio has the fake engine, two models for pictures, "one" (edits) and
/// "two", and two for videos, "reel" (which can begin with a picture) and "words".
pub fn settings(folder: &Path) -> Settings {
    let engine = folder.join("sd-server");
    // Put in place by another program: a file this one has open for writing cannot be run,
    // and a test beside this one may start a program, which holds it open, at that moment.
    let source = folder.join("engine.py");
    std::fs::write(&source, FAKE).unwrap();
    assert!(std::process::Command::new("install").args(["-m", "755"]).arg(&source).arg(&engine).status().unwrap().success());
    let files = folder.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let card = |id: &str, edits: bool| {
        std::fs::write(files.join(format!("{id}.gguf")), b"x").unwrap();
        json!({"id": id, "name": id, "files": {"diffusion-model": format!("{id}.gguf")}, "steps": 1, "cfg": 1.0,
               "size": 256, "edits": edits, "memory_gb": 0.5})
    };
    let clips = |id: &str, from_picture: bool| {
        let mut card = card(id, false);
        card["video"] = json!({"fps": 8, "frames": 9, "max_frames": 33, "from_picture": from_picture, "flow_shift": 3.0});
        card
    };
    let studio = folder.join("studio");
    std::fs::create_dir_all(&studio).unwrap();
    let models = [card("one", true), card("two", false), clips("reel", true), clips("words", false)];
    let saved = json!({"models": models, "chosen": {"create": "one", "edit": "one", "video": "reel"}});
    std::fs::write(studio.join("models.json"), saved.to_string()).unwrap();
    let mut settings = Settings::default();
    settings.app.data_dir = folder.to_string_lossy().into();
    settings.memory.enabled = false;
    settings.studio.engine = engine.to_string_lossy().into();
    settings.studio.models_dir = files.to_string_lossy().into();
    settings
}

pub fn studio(settings: Settings) -> Arc<Studio> {
    let bus = EventBus::new();
    let catalog = Arc::new(crate::providers::Catalog::new(&settings));
    Studio::new(&settings, QuickModel::new(catalog, "none/none"), bus, narrator())
}

fn order(prompt: &str) -> Order {
    Order { prompt: prompt.into(), ..Default::default() }
}

pub async fn over(studio: &Studio, id: &str) -> Job {
    for _ in 0..300 {
        if let Some(job) = studio.jobs().into_iter().find(|j| j.id == id && j.is_over()) {
            return job;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the job never ended: {:?}", studio.jobs());
}

#[tokio::test]
async fn a_picture_is_drawn_then_one_thing_in_it_is_changed() {
    let dir = tempfile::tempdir().unwrap();
    let studio = studio(settings(dir.path()));
    let first = studio.start(Order { shape: "wide".into(), style: "photo".into(), ..order("a sea") }).unwrap();
    let first = over(&studio, &first.id).await;
    assert_eq!((first.state, first.error.as_str()), ("done", ""));
    let sea = studio.library.get(first.picture.as_deref().unwrap()).unwrap();
    assert_eq!((sea.width, sea.height, sea.prompt.as_str()), (256, 144, "a sea"));
    assert!(sea.sent.contains("photograph"));

    // Brought in larger than the model draws, with detail that must survive.
    let mine = RgbImage::from_fn(512, 512, |x, y| Rgb([(x % 60) as u8, (110 + y % 20) as u8, 200]));
    let mine = studio.bring(library::png(&mine).unwrap()).await.unwrap();
    let mut mask = GrayImage::new(512, 512);
    for y in 200..320 {
        for x in 180..330 {
            mask.put_pixel(x, y, Luma([255]));
        }
    }
    let source = Source { picture: mine.id.clone(), place: Place::Marked(mask.clone()) };
    let job = studio.start(Order { source: Some(source), ..order("a red box") }).unwrap();
    let job = over(&studio, &job.id).await;
    assert_eq!(job.state, "done", "{}", job.error);
    let changed = studio.library.get(job.picture.as_deref().unwrap()).unwrap();
    assert_eq!((changed.parent.as_deref(), changed.width), (Some(mine.id.as_str()), 512));
    let read = |id: &str| library::read_picture(&std::fs::read(studio.library.file(id).unwrap()).unwrap()).unwrap();
    let (before, after) = (read(&mine.id), read(&changed.id));
    assert_ne!(before, after);
    assert!(before.enumerate_pixels().all(|(x, y, p)| mask.get_pixel(x, y)[0] > 0 || p == after.get_pixel(x, y)));
    studio.close();
}

#[tokio::test]
async fn another_model_is_another_start_and_one_job_draws_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let studio = studio(settings(dir.path()));
    let slow = studio.start(order("slow")).unwrap();
    let waits = studio.start(Order { model: "two".into(), ..order("a hill") }).unwrap();
    let never = studio.start(order("a lake")).unwrap();
    for _ in 0..200 {
        if studio.jobs().iter().any(|j| j.id == slow.id && j.done == Some(1)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let state = |id: &str| studio.jobs().into_iter().find(|j| j.id == id).unwrap().state;
    assert_eq!((state(&slow.id), state(&waits.id)), ("working", "waiting"));
    assert_eq!(studio.cancel(Some(&never.id)), 1);
    assert_eq!(over(&studio, &never.id).await.state, "cancelled");
    assert_eq!(studio.cancel(Some(&slow.id)), 1);
    assert_eq!(over(&studio, &slow.id).await.state, "cancelled");
    assert_eq!(over(&studio, &waits.id).await.state, "done");
    let starts = std::fs::read_to_string(dir.path().join("studio/starts.txt")).unwrap();
    let starts: Vec<&str> = starts.lines().collect();
    assert_eq!(starts.len(), 2, "{starts:?}");
    assert!(starts[0].ends_with("one.gguf 4") && starts[1].ends_with("two.gguf 4"), "{starts:?}");
    assert!(studio.engine.is_running());
    studio.close();
    assert!(!studio.engine.is_running());
}

#[tokio::test]
async fn failures_are_told_and_the_next_picture_still_works() {
    let dir = tempfile::tempdir().unwrap();
    let studio = studio(settings(dir.path()));
    for (prompt, why) in [("bad", "no luck"), ("crash", "out of memory")] {
        let job = studio.start(order(prompt)).unwrap();
        let job = over(&studio, &job.id).await;
        assert!(job.state == "failed" && job.error.contains(why), "{prompt}: {job:?}");
    }
    let job = studio.start(order("a tree")).unwrap();
    assert_eq!(over(&studio, &job.id).await.state, "done");
    studio.close();
}

#[tokio::test]
async fn wrong_orders_are_refused_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let studio = studio(settings(dir.path()));
    let picture = studio.bring(library::png(&RgbImage::new(64, 64)).unwrap()).await.unwrap().id;
    let source = |place| Some(Source { picture: picture.clone(), place });
    assert!(studio.start(order(" ")).is_err());
    assert!(studio.start(Order { style: "ugly".into(), ..order("x") }).is_err());
    assert!(studio.start(Order { model: "FLUX.2 klein".into(), ..order("x") }).unwrap_err().contains("needs files"));
    assert!(studio.start(Order { model: "two".into(), source: source(Place::Whole), ..order("x") }).is_err());
    assert!(studio.start(Order { source: source(Place::Marked(GrayImage::new(9, 9))), ..order("x") }).is_err());
    assert!(studio.start(Order { source: source(Place::Marked(GrayImage::new(64, 64))), ..order("x") }).is_err());
    assert!(studio.jobs().is_empty());
}

#[test]
fn sizes_fit_the_models() {
    assert_eq!(dimensions(512, 1.0), (512, 512));
    assert_eq!(dimensions(1024, 16.0 / 9.0), (1024, 576));
    assert_eq!(dimensions(512, 3.0 / 4.0), (384, 512));
    assert!(has_arabic("ارسم cat") && !has_arabic("cat"));
    let cards: BTreeMap<&str, f64> = SHAPES.iter().copied().collect();
    assert_eq!(cards.len(), SHAPES.len());
}

/// Two real pictures: `JARVIS_STUDIO_PAIR=before.png:after.png` writes `/out.png` next to
/// the second one.
#[test]
#[ignore = "needs two pictures"]
fn the_changed_place_of_a_real_pair() {
    let pair = std::env::var("JARVIS_STUDIO_PAIR").unwrap();
    let (before, after) = pair.split_once(':').unwrap();
    let read = |path: &str| library::read_picture(&std::fs::read(path).unwrap()).unwrap();
    let (original, changed) = (read(before), read(after));
    let mask = area::changed_place(&original, &changed).unwrap();
    println!("{:?}", area::bounds(&mask));
    let (width, height) = original.dimensions();
    area::paste(&original, &changed, Rect { x: 0, y: 0, width, height }, &mask).save(Path::new(after).with_file_name("out.png")).unwrap();
}

#[tokio::test]
async fn an_engine_a_dead_jarvis_left_is_ended_and_another_program_is_not() {
    let folder = tempfile::tempdir().unwrap();
    let studio = studio(settings(folder.path()));
    let home = folder.path().join("studio");
    // "sleep", under the engine's name or its own; no process has the owner's number.
    let left = |name: &Path| {
        use std::os::unix::process::CommandExt;
        let child = std::process::Command::new("sleep").arg0(name).arg("60").spawn().unwrap();
        std::fs::write(home.join("engine.pid"), format!("{} {}", child.id(), i32::MAX)).unwrap();
        child
    };
    let mut other = left(Path::new("sleep"));
    let job = studio.start(order("a sea")).unwrap();
    assert_eq!(over(&studio, &job.id).await.state, "done");
    assert!(other.try_wait().unwrap().is_none());
    other.kill().unwrap();
    other.wait().unwrap();

    studio.engine.stop();
    let mut engine = left(studio.engine.binary());
    let job = studio.start(order("a hill")).unwrap();
    assert_eq!(over(&studio, &job.id).await.state, "done");
    assert!(engine.try_wait().unwrap().is_some());
    studio.close();
}

#[test]
fn every_style_and_shape_has_a_name_on_the_page() {
    let page = include_str!("../../../ui/studio.js");
    let names = STYLES.iter().map(|s| format!("stS_{}:", s.0)).chain(SHAPES.iter().map(|s| format!("stH_{}:", s.0)));
    for name in names {
        assert!(page.contains(&name), "{name}");
    }
}

/// What ffprobe says: width, height and length.
fn played(file: &Path) -> (u32, u32, f64) {
    let out = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v", "-show_entries", "stream=width,height:format=duration", "-of", "csv=p=0"])
        .arg(file).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let numbers: Vec<f64> = text.split([',', '\n']).filter_map(|n| n.trim().parse().ok()).collect();
    (numbers[0] as u32, numbers[1] as u32, numbers[2])
}

/// A second of a tone.
pub fn tone() -> Vec<u8> {
    std::process::Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "sine=d=1", "-f", "wav", "-"]).output().unwrap().stdout
}

#[tokio::test]
async fn clips_are_made_and_joined_with_pictures_to_a_film() {
    if crate::tools::exec::which("ffmpeg").is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let studio = studio(settings(dir.path()));
    let picture = studio.start(order("a sea")).unwrap();
    let picture = over(&studio, &picture.id).await.picture.unwrap();

    // A clip that begins with the picture: its shape, and the frames these models can draw.
    let clip = |seconds| Order {
        video: true, seconds: Some(seconds), source: Some(Source { picture: picture.clone(), place: Place::Whole }), ..order("waves")
    };
    assert_eq!(studio.estimate(clip(2.0)).unwrap(), None);
    let job = studio.start(clip(2.0)).unwrap();
    let job = over(&studio, &job.id).await;
    assert_eq!((job.state, job.error.as_str(), job.work), ("done", "", Work::Video));
    let made = studio.library.get(job.picture.as_deref().unwrap()).unwrap();
    assert_eq!((made.video.as_ref().unwrap().frames, made.parent.as_deref()), (17, Some(picture.as_str())));
    let file = studio.library.video_file(&made.id).unwrap();
    let (width, height, length) = played(&file);
    assert_eq!((width, height), (256, 256));
    assert!((length - 17.0 / 8.0).abs() < 0.2, "{length}");
    // Twice the frames are told to take more than twice as long.
    let time = studio.estimate(clip(4.0)).unwrap().unwrap();
    assert!((time / made.seconds - (33.0_f64 / 17.0).powf(1.3)).abs() < 0.01);

    let film = FilmOrder {
        parts: vec![picture.clone(), made.id.clone(), picture.clone()], seconds: Some(1.5), fade: true, size: Some(320),
        sound: Some(tone()), title: "my film".into(), ..Default::default()
    };
    let job = studio.start_film(film).unwrap();
    let job = over(&studio, &job.id).await;
    assert_eq!((job.state, job.error.as_str()), ("done", ""));
    let film = studio.library.get(job.picture.as_deref().unwrap()).unwrap();
    let file = studio.library.video_file(&film.id).unwrap();
    let (width, height, length) = played(&file);
    assert_eq!((width, height), (320, 320), "the shape of the first part");
    assert!((length - film.video.as_ref().unwrap().length).abs() < 0.2, "{length}");

    // A video is no picture to change, and goes with its file.
    let source = Source { picture: film.id.clone(), place: Place::Whole };
    assert!(studio.start(Order { source: Some(source), ..order("x") }).unwrap_err().contains("video"));
    studio.library.remove(&film.id).unwrap();
    assert!(!file.exists());
    let left = std::fs::read_dir(dir.path().join("studio")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("making"));
    assert_eq!(left.count(), 0);
    studio.close();
}

#[tokio::test]
async fn wrong_videos_are_refused_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let studio = studio(settings(dir.path()));
    let picture = studio.bring(library::png(&RgbImage::new(64, 64)).unwrap()).await.unwrap().id;
    let wrong = |model: &str, video: bool| {
        let source = video.then(|| Source { picture: picture.clone(), place: Place::Whole });
        studio.start(Order { model: model.into(), video, source, ..order("waves") }).unwrap_err()
    };
    assert!(wrong("words", true).contains("cannot begin a video with a picture"));
    assert!(wrong("one", true).contains("cannot make videos"));
    assert!(wrong("reel", false).contains("cannot create pictures"));
    let film = |parts: Vec<String>, seconds| studio.start_film(FilmOrder { parts, seconds, ..Default::default() }).map(|_| ());
    assert!(film(vec![], None).is_err());
    assert!(film(vec!["../x".into()], None).is_err());
    assert!(film(vec![picture.clone()], Some(0.0)).is_err());
    assert!(film(vec![picture.clone(); video::MOST_PARTS + 1], None).is_err());
}

/// Reads with a second of a tone; "mute" cannot be read.
pub fn narrator() -> Narrator {
    Arc::new(|text, voice| Box::pin(async move {
        if text.contains("mute") {
            return Err("no voice could read the text".into());
        }
        let samples = (0..24_000).map(|i| ((f64::from(i) * 0.1).sin() * 9000.0) as i16).collect();
        Ok(crate::voice::tts::AudioClip { samples, rate: 24_000, engine: "fake".into(), voice })
    }))
}
