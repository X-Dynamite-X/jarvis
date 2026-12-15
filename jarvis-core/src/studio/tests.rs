use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use image::{Luma, Rgb};

use super::*;

/// A stand-in for `sd-server`: draws one color, or paints a red square on the picture it is
/// given; "crash" ends it, "slow" never finishes, "bad" fails. It writes its starts down.
const FAKE: &str = r#"#!/usr/bin/env python3
import base64, json, os, struct, sys, zlib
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

/// Settings whose studio has the fake engine and two models, "one" (edits) and "two".
pub fn settings(folder: &Path) -> Settings {
    let engine = folder.join("sd-server");
    std::fs::write(&engine, FAKE).unwrap();
    std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).unwrap();
    let files = folder.join("files");
    std::fs::create_dir_all(&files).unwrap();
    let card = |id: &str, edits: bool| {
        std::fs::write(files.join(format!("{id}.gguf")), b"x").unwrap();
        json!({"id": id, "name": id, "files": {"diffusion-model": format!("{id}.gguf")}, "steps": 1, "cfg": 1.0,
               "size": 256, "edits": edits, "memory_gb": 0.5})
    };
    let studio = folder.join("studio");
    std::fs::create_dir_all(&studio).unwrap();
    let saved = json!({"models": [card("one", true), card("two", false)], "chosen": {"create": "one", "edit": "one"}});
    std::fs::write(studio.join("models.json"), saved.to_string()).unwrap();
    let mut settings = Settings::default();
    settings.app.data_dir = folder.to_string_lossy().into();
    settings.memory.enabled = false;
    settings.studio.engine = engine.to_string_lossy().into();
    settings.studio.models_dir = files.to_string_lossy().into();
    settings
}

fn studio(folder: &Path) -> Arc<Studio> {
    let (settings, bus) = (settings(folder), EventBus::new());
    let catalog = Arc::new(crate::providers::Catalog::new(&settings));
    Studio::new(&settings, QuickModel::new(catalog, "none/none"), bus)
}

fn order(prompt: &str) -> Order {
    Order { prompt: prompt.into(), ..Default::default() }
}

async fn over(studio: &Studio, id: &str) -> Job {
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
    let studio = studio(dir.path());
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
    let studio = studio(dir.path());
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
    let studio = studio(dir.path());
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
    let studio = studio(dir.path());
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
    let studio = studio(folder.path());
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
