//! Knowing the owner's face: a detector (YuNet, MIT) finds faces in a camera frame and
//! SFace (Apache 2.0) turns each into 128 numbers that are close for the same person.
//!
//! Both models come from OpenCV Zoo, once, when a face is first enrolled (39 MB), and are
//! checked against their known SHA-256. The faceprint stays in `<data>/faceprint.json`;
//! frames are never saved. Like the voiceprint it is a convenience, not a lock: a good
//! photo of you can fool it, so it opens nothing. The guard uses it to not alarm at you.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ort::session::Session;
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{arg_str, schema, Assessment, Registry, Tool};
use crate::gestures::camera::{Camera, Frame};
use crate::gestures::crop::Letterbox;
use crate::life::store::JsonFile;
use crate::permissions::Risk;

struct Model {
    file: &'static str,
    url: &'static str,
    sha256: &'static str,
}

const FINDER: Model = Model {
    file: "face_detection_yunet_2023mar.onnx",
    url: "https://huggingface.co/opencv/face_detection_yunet/resolve/main/face_detection_yunet_2023mar.onnx",
    sha256: "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
};
const READER: Model = Model {
    file: "face_recognition_sface_2021dec.onnx",
    url: "https://huggingface.co/opencv/face_recognition_sface/resolve/main/face_recognition_sface_2021dec.onnx",
    sha256: "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79",
};

const FIND_SIZE: usize = 640;
const FACE_SIZE: usize = 112;
const MIN_SCORE: f32 = 0.7;
const MAX_OVERLAP: f32 = 0.3;
/// OpenCV's own threshold for "the same person" (cosine).
const SAME: f32 = 0.363;
/// Looks kept at enrolment.
const LOOKS: usize = 5;
/// Where eyes, nose and mouth corners sit in the picture SFace reads (112 × 112).
const TEMPLATE: [(f32, f32); 5] = [(38.2946, 51.6963), (73.5318, 51.5014), (56.0252, 71.7366), (41.5493, 92.3655), (70.7299, 92.2041)];

#[derive(Debug, Clone)]
pub struct Face {
    /// x1, y1, x2, y2 in frame pixels.
    rect: [f32; 4],
    /// Eyes, nose, mouth corners, in frame pixels.
    points: [(f32, f32); 5],
    score: f32,
}

impl Face {
    /// Looking at the camera: from the side a face is too little like itself to learn.
    fn is_straight(&self) -> bool {
        let [left, right, nose, ..] = self.points;
        let eyes = right.0 - left.0;
        eyes > 0.3 * (self.rect[2] - self.rect[0]) && nose.0 > left.0 + 0.2 * eyes && nose.0 < right.0 - 0.2 * eyes
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Who {
    Nobody,
    Owner,
    /// Someone, but turned away or without a clear face: it may be the owner.
    Unclear,
    Someone,
}

#[derive(Default, Serialize, Deserialize)]
struct Print {
    #[serde(default)]
    looks: Vec<Vec<f32>>,
}

struct Sessions {
    finder: Session,
    reader: Session,
}

pub struct FaceId {
    folder: PathBuf,
    print: JsonFile,
    sessions: Mutex<Option<Sessions>>,
}

fn overlap(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let both = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0) * (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let area = |r: &[f32; 4]| (r[2] - r[0]) * (r[3] - r[1]);
    both / (area(a) + area(b) - both).max(f32::EPSILON)
}

/// The turn, scale and shift that bring `from` closest to `to`: to = a·from + b, with
/// points as complex numbers.
fn fit(from: &[(f32, f32); 5], to: &[(f32, f32); 5]) -> ((f32, f32), (f32, f32)) {
    let middle = |p: &[(f32, f32); 5]| (p.iter().map(|q| q.0).sum::<f32>() / 5.0, p.iter().map(|q| q.1).sum::<f32>() / 5.0);
    let (mf, mt) = (middle(from), middle(to));
    let (mut re, mut im, mut size) = (0.0, 0.0, 0.0);
    for (f, t) in from.iter().zip(to) {
        let ((fx, fy), (tx, ty)) = ((f.0 - mf.0, f.1 - mf.1), (t.0 - mt.0, t.1 - mt.1));
        re += fx * tx + fy * ty;
        im += fx * ty - fy * tx;
        size += fx * fx + fy * fy;
    }
    let a = (re / size.max(f32::EPSILON), im / size.max(f32::EPSILON));
    (a, (mt.0 - (a.0 * mf.0 - a.1 * mf.1), mt.1 - (a.0 * mf.1 + a.1 * mf.0)))
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let norm = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (norm(a) * norm(b)).max(f32::EPSILON)
}

impl Sessions {
    fn open(folder: &Path) -> anyhow::Result<Self> {
        let open = |model: &Model| -> anyhow::Result<Session> { Ok(Session::builder()?.with_intra_threads(2)?.commit_from_file(folder.join(model.file))?) };
        Ok(Self { finder: open(&FINDER)?, reader: open(&READER)? })
    }

    /// The faces in `frame`, the largest first.
    fn faces(&mut self, frame: &Frame) -> anyhow::Result<Vec<Face>> {
        let fit = Letterbox::new(frame, FIND_SIZE);
        let rgb = fit.input(frame, true);
        let plane = FIND_SIZE * FIND_SIZE;
        // YuNet takes blue, green, red planes of 0..255.
        let input: Vec<f32> = [2, 1, 0].iter().flat_map(|c| rgb[c * plane..(c + 1) * plane].iter().map(|v| v * 255.0)).collect();
        let name = self.finder.inputs[0].name.clone();
        let outputs = self.finder.run(ort::inputs![name => Tensor::from_array(([1usize, 3, FIND_SIZE, FIND_SIZE], input))?])?;
        let back = |x: f32, y: f32| ((x - fit.pad.0) / fit.scale, (y - fit.pad.1) / fit.scale);
        let mut found: Vec<Face> = vec![];
        for stride in [8usize, 16, 32] {
            let read = |name: &str| -> anyhow::Result<&[f32]> { Ok(outputs[format!("{name}_{stride}").as_str()].try_extract_tensor::<f32>()?.1) };
            let (class, object, boxes, points) = (read("cls")?, read("obj")?, read("bbox")?, read("kps")?);
            let side = FIND_SIZE / stride;
            anyhow::ensure!(class.len() == side * side && boxes.len() == side * side * 4 && points.len() == side * side * 10, "the face model gave an unexpected shape");
            let s = stride as f32;
            for i in 0..side * side {
                let score = (class[i].clamp(0.0, 1.0) * object[i].clamp(0.0, 1.0)).sqrt();
                if score < MIN_SCORE {
                    continue;
                }
                let (col, row) = ((i % side) as f32, (i / side) as f32);
                let b = &boxes[i * 4..i * 4 + 4];
                let (cx, cy, w, h) = ((col + b[0]) * s, (row + b[1]) * s, b[2].exp() * s, b[3].exp() * s);
                let (x1, y1) = back(cx - w / 2.0, cy - h / 2.0);
                let (x2, y2) = back(cx + w / 2.0, cy + h / 2.0);
                let k = &points[i * 10..i * 10 + 10];
                found.push(Face { rect: [x1, y1, x2, y2], points: std::array::from_fn(|n| back((col + k[n * 2]) * s, (row + k[n * 2 + 1]) * s)), score });
            }
        }
        found.sort_by(|a, b| b.score.total_cmp(&a.score));
        let mut kept: Vec<Face> = vec![];
        for face in found {
            if kept.iter().all(|k| overlap(&k.rect, &face.rect) < MAX_OVERLAP) {
                kept.push(face);
            }
        }
        kept.sort_by(|a, b| (b.rect[2] - b.rect[0]).total_cmp(&(a.rect[2] - a.rect[0])));
        Ok(kept)
    }

    /// The face's 128 numbers.
    fn read(&mut self, frame: &Frame, face: &Face) -> anyhow::Result<Vec<f32>> {
        let (a, b) = fit(&face.points, &TEMPLATE);
        let size = (a.0 * a.0 + a.1 * a.1).max(f32::EPSILON);
        let plane = FACE_SIZE * FACE_SIZE;
        let mut input = vec![0.0; plane * 3];
        for v in 0..FACE_SIZE {
            for u in 0..FACE_SIZE {
                // Back from the template to the frame: (p - b) / a.
                let (x, y) = (u as f32 - b.0, v as f32 - b.1);
                let rgb = frame.sample((x * a.0 + y * a.1) / size, (y * a.0 - x * a.1) / size);
                for (c, value) in rgb.into_iter().enumerate() {
                    input[c * plane + v * FACE_SIZE + u] = value * 255.0;
                }
            }
        }
        let name = self.reader.inputs[0].name.clone();
        let outputs = self.reader.run(ort::inputs![name => Tensor::from_array(([1usize, 3, FACE_SIZE, FACE_SIZE], input))?])?;
        Ok(outputs[0].try_extract_tensor::<f32>()?.1.to_vec())
    }
}

async fn fetch(folder: &Path, model: &Model) -> Result<(), String> {
    let target = folder.join(model.file);
    if target.is_file() {
        return Ok(());
    }
    let failed = |e: reqwest::Error| format!("face model download: {e}");
    let response = reqwest::Client::new().get(model.url).timeout(Duration::from_secs(300)).send().await
        .and_then(reqwest::Response::error_for_status).map_err(failed)?;
    let bytes = response.bytes().await.map_err(failed)?;
    if format!("{:x}", Sha256::digest(&bytes)) != model.sha256 {
        return Err(format!("{} is not the file that was expected: not used", model.file));
    }
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let part = target.with_extension("part");
    std::fs::write(&part, &bytes).and_then(|()| std::fs::rename(&part, &target)).map_err(|e| e.to_string())
}

impl FaceId {
    pub fn new(data: &Path) -> Self {
        Self { folder: data.join("models"), print: JsonFile::new(data.join("faceprint.json")), sessions: Mutex::new(None) }
    }

    pub fn enrolled(&self) -> bool {
        !self.print.read::<Print>().looks.is_empty()
    }

    pub fn forget(&self) -> bool {
        std::fs::remove_file(self.print.path()).is_ok()
    }

    pub async fn download(&self) -> Result<(), String> {
        fetch(&self.folder, &FINDER).await?;
        fetch(&self.folder, &READER).await
    }

    fn with<R>(&self, work: impl FnOnce(&mut Sessions) -> anyhow::Result<R>) -> Result<R, String> {
        let mut sessions = self.sessions.lock().unwrap();
        if sessions.is_none() {
            *sessions = Some(Sessions::open(&self.folder).map_err(|e| format!("face models: {e}"))?);
        }
        sessions.as_mut().map_or_else(|| Err("face models are not loaded".into()), |s| work(s).map_err(|e| e.to_string()))
    }

    /// The numbers of the only face in view, when it looks at the camera; else what is wrong.
    fn look(&self, frame: &Frame) -> Result<Result<Vec<f32>, &'static str>, String> {
        self.with(|s| {
            let faces = s.faces(frame)?;
            Ok(match faces.as_slice() {
                [] => Err("no face is in view: sit in front of the camera, in good light"),
                [face] if face.is_straight() => Ok(s.read(frame, face)?),
                [_] => Err("the face is turned away: look straight at the camera itself, not at the screen"),
                _ => Err("more than one face is in view: be alone in front of the camera"),
            })
        })
    }

    /// Whose face is in the frame. A clear stranger beside the owner counts as someone.
    pub fn who(&self, frame: &Frame) -> Result<Who, String> {
        let looks = self.print.read::<Print>().looks;
        self.with(|s| {
            let mut who = Who::Nobody;
            for face in s.faces(frame)? {
                let numbers = s.read(frame, &face)?;
                if looks.iter().any(|l| cosine(l, &numbers) >= SAME) {
                    who = Who::Owner;
                } else if looks.is_empty() || face.is_straight() {
                    return Ok(Who::Someone);
                } else if who == Who::Nobody {
                    who = Who::Unclear;
                }
            }
            Ok(who)
        })
    }

    /// Learn the owner's face from the camera: several looks, over a few seconds.
    fn enroll(&self, device: &str) -> Result<String, String> {
        let camera = Camera::open(device, 640, 360).map_err(|e| e.to_string())?;
        let until = Instant::now() + Duration::from_secs(25);
        let mut looks: Vec<Vec<f32>> = vec![];
        let mut last = Instant::now();
        let mut problem = "the camera gave no picture";
        while looks.len() < LOOKS {
            if Instant::now() > until {
                return Err(problem.into());
            }
            let Some(frame) = camera.next(Duration::from_secs(5)).map_err(|e| format!("{e} (is another program using the camera?)"))? else { continue };
            // One look a second, so that they differ a little.
            if last.elapsed() < Duration::from_secs(1) {
                continue;
            }
            last = Instant::now();
            let look = match self.look(&frame)? {
                Ok(look) => look,
                Err(why) => { problem = why; continue }
            };
            if looks.iter().any(|l| cosine(l, &look) < SAME) {
                problem = "different faces were in view: be alone in front of the camera";
                continue;
            }
            looks.push(look);
        }
        self.print.write(&Print { looks }).map_err(|e| e.to_string())?;
        Ok("your face is known now: the guard will not raise the alarm for you".into())
    }

    fn check(&self, device: &str) -> Result<String, String> {
        if !self.enrolled() {
            return Err("no face enrolled yet".into());
        }
        let camera = Camera::open(device, 640, 360).map_err(|e| e.to_string())?;
        let until = Instant::now() + Duration::from_secs(8);
        while Instant::now() < until {
            let Some(frame) = camera.next(Duration::from_secs(5)).map_err(|e| format!("{e} (is another program using the camera?)"))? else { continue };
            match self.who(&frame)? {
                Who::Owner => return Ok("this is the owner".into()),
                Who::Someone => return Ok("this is not the owner (or someone else is in view too)".into()),
                Who::Nobody | Who::Unclear => {}
            }
        }
        Ok("no clear face in view (look straight at the camera)".into())
    }
}

async fn tool(face: Arc<FaceId>, device: String, args: Value) -> Result<String, String> {
    let action = arg_str(&args, "action");
    match action.as_str() {
        "forget" => return Ok(if face.forget() { "the faceprint is deleted" } else { "no face was enrolled" }.into()),
        "enroll" | "check" => {}
        _ => return Ok(if face.enrolled() { "a face is enrolled" } else { "no face enrolled yet" }.into()),
    }
    face.download().await?;
    let enroll = action == "enroll";
    tokio::task::spawn_blocking(move || if enroll { face.enroll(&device) } else { face.check(&device) }).await.map_err(|e| e.to_string())?
}

pub fn register(registry: &mut Registry, face: Arc<FaceId>, device: String) {
    registry.add(
        Tool::new("face_id", "The owner's face, for the guard: status, enroll (tell the user first to sit alone in good light \
            and look straight at the camera, not the screen, for some seconds), check who is in front of the camera, or forget it. The faceprint stays on this computer.",
            schema(json!({"action": {"type": "string", "enum": ["status", "enroll", "check", "forget"], "default": "status"}}), &[]),
            Risk::Write,
            move |a| tool(face.clone(), device.clone(), a))
            .with_assess(|a| Assessment::of(if matches!(arg_str(a, "action").as_str(), "" | "status") { Risk::Read } else { Risk::Write }))
            .with_summary(|a| match arg_str(a, "action").as_str() {
                "enroll" => "حفظ بصمة وجهك من الكاميرا".into(),
                "check" => "التعرف على الوجه أمام الكاميرا".into(),
                "forget" => "حذف بصمة الوجه".into(),
                _ => "حالة بصمة الوجه".to_string(),
            })
            .private()
            .tags(&["vision"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fit_undoes_a_turn() {
        // The template turned a quarter, doubled and moved.
        let from = TEMPLATE.map(|(x, y)| (-y * 2.0 + 300.0, x * 2.0 + 40.0));
        let (a, b) = fit(&from, &TEMPLATE);
        for (f, t) in from.iter().zip(TEMPLATE) {
            let (x, y) = (a.0 * f.0 - a.1 * f.1 + b.0, a.0 * f.1 + a.1 * f.0 + b.1);
            assert!((x - t.0).abs() < 0.01 && (y - t.1).abs() < 0.01, "{x} {y} {t:?}");
        }
    }

    #[test]
    fn a_turned_face_is_not_learnt() {
        // The turned one as a webcam gave it.
        let face = |rect, points| Face { rect, points, score: 0.8 };
        let turned = face([380.0, 191.0, 446.0, 287.0], [(424.0, 225.0), (436.0, 223.0), (442.0, 240.0), (425.0, 265.0), (434.0, 260.0)]);
        let straight = face([300.0, 180.0, 380.0, 290.0], [(322.0, 222.0), (358.0, 223.0), (340.0, 242.0), (325.0, 262.0), (355.0, 263.0)]);
        assert!(!turned.is_straight() && straight.is_straight());
    }

    /// Needs the models: `JARVIS_FACE_MODELS=<folder> cargo test -- --ignored face`.
    #[test]
    #[ignore]
    fn the_same_face_is_known_again() {
        let folder = PathBuf::from(std::env::var("JARVIS_FACE_MODELS").unwrap());
        let image = image::load_from_memory(include_bytes!("../../tests/data/body/pose.jpg")).unwrap();
        let frame = |image: image::DynamicImage| { let i = image.to_rgb8(); Frame { width: i.width() as usize, height: i.height() as usize, rgb: i.into_raw() } };
        let data = tempfile::tempdir().unwrap();
        let face = FaceId { folder, ..FaceId::new(data.path()) };
        let whole = frame(image.clone());
        // The face in this picture is turned: good to compare, refused for enrolment.
        let read = |frame: &Frame| face.with(|s| { let found = s.faces(frame)?; s.read(frame, &found[0]) }).unwrap();
        let look = read(&whole);
        assert!(face.look(&whole).unwrap().is_err());
        assert_eq!(look.len(), 128);
        let smaller = read(&frame(image.resize(700, 700, image::imageops::FilterType::Triangle).brighten(25)));
        assert!(cosine(&look, &smaller) > 0.7, "{}", cosine(&look, &smaller));
        assert_eq!(face.who(&whole).unwrap(), Who::Someone, "nobody is enrolled");
        face.print.write(&Print { looks: vec![smaller] }).unwrap();
        assert_eq!(face.who(&whole).unwrap(), Who::Owner);
        // Someone else's numbers are far away.
        face.print.write(&Print { looks: vec![look.iter().rev().copied().collect()] }).unwrap();
        assert_eq!(face.who(&whole).unwrap(), Who::Unclear, "not known, but turned away");
        assert_eq!(face.who(&Frame { width: 64, height: 36, rgb: vec![0; 64 * 36 * 3] }).unwrap(), Who::Nobody);
    }
}
