//! Who is speaking: the owner of this computer, maybe them, or someone else.
//!
//! You record five sentences once (`jarvis voice-enroll`, better at different times of the
//! day). A small speaker model (WeSpeaker ResNet34, ONNX, about 25 MB, on the CPU) turns
//! each into a voiceprint; their average is kept in `<data>/voiceprint.json` (readable by
//! you only, the same file as Python Jarvis). Every spoken turn is then compared with it:
//!
//! - `known`: sounds like you, everything works as before;
//! - `unsure`: could be you, answers, but nothing is approved by voice (screen only);
//! - `stranger`: someone else, only the time and the weather, no memory, no other tool.
//!
//! This is a convenience, not strong security: a recording or a cloned voice can fool it.
//! It never approves a dangerous action on its own; those still need the screen.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ort::session::Session;
use ort::value::Tensor;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub const MODEL_URL: &str =
    "https://huggingface.co/Wespeaker/wespeaker-voxceleb-resnet34-LM/resolve/main/voxceleb_resnet34_LM.onnx";
pub const MODEL_FILE: &str = "voxceleb_resnet34_LM.onnx";
pub const PRINT_FILE: &str = "voiceprint.json";
const RATE: usize = 16_000;
/// Shorter than this says too little about the voice.
const MIN_SAMPLES: usize = RATE;
/// What someone else may still ask for.
pub const GUEST_TOOLS: [&str; 3] = ["get_time", "world_time", "get_weather"];

pub const ENROLL_PROMPTS_AR: [&str; 5] = [
    "مرحبا جارفيس، هذا صوتي وأنا صاحب هذا الجهاز.",
    "اليوم الطقس جميل وبدي أشتغل على مشروعي شوي.",
    "افتح لي البريد وذكّرني بموعد الاجتماع بكرة الساعة عشرة.",
    "واحد، اتنين، تلاتة، أربعة، خمسة، ستة، سبعة، تمانية، تسعة، عشرة.",
    "شو الأخبار؟ احكيلي باختصار عن أهم شي صار اليوم.",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Known,
    Unsure,
    Stranger,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Known => "known",
            Level::Unsure => "unsure",
            Level::Stranger => "stranger",
        }
    }
}

tokio::task_local! {
    /// The voice of the current spoken turn, when it was checked.
    pub static SPEAKER: Level;
}

fn current() -> Option<Level> {
    SPEAKER.try_with(|level| *level).ok()
}

/// True while someone other than the owner speaks.
pub fn guest() -> bool {
    current() == Some(Level::Stranger)
}

/// Whether the voice of this turn may use `tool`.
pub fn guest_allows(tool: &str) -> bool {
    !guest() || GUEST_TOOLS.contains(&tool)
}

#[derive(Debug, Clone, Copy)]
pub struct Verdict {
    pub level: Level,
    pub score: f32,
}

// -- features ----------------------------------------------------------------------------

/// In-place radix-2 FFT of `re`/`im` (length a power of two).
fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut size = 2;
    while size <= n {
        let angle = -2.0 * std::f64::consts::PI / size as f64;
        for start in (0..n).step_by(size) {
            for k in 0..size / 2 {
                let (sin, cos) = (angle * k as f64).sin_cos();
                let (a, b) = (start + k, start + k + size / 2);
                let (tr, ti) = (re[b] * cos - im[b] * sin, re[b] * sin + im[b] * cos);
                (re[b], im[b]) = (re[a] - tr, im[a] - ti);
                re[a] += tr;
                im[a] += ti;
            }
        }
        size *= 2;
    }
}

fn mel(hz: f64) -> f64 {
    1127.0 * (hz / 700.0).ln_1p()
}

/// Triangular mel filters from 20 Hz to Nyquist, as Kaldi makes them.
fn mel_filters(bins: usize, fft_size: usize) -> Vec<Vec<f64>> {
    let (low, high) = (mel(20.0), mel(RATE as f64 / 2.0));
    let edges: Vec<f64> = (0..bins + 2).map(|i| low + (high - low) * i as f64 / (bins + 1) as f64).collect();
    let freqs: Vec<f64> = (0..=fft_size / 2).map(|k| mel(k as f64 * RATE as f64 / fft_size as f64)).collect();
    (0..bins)
        .map(|i| {
            let (left, centre, right) = (edges[i], edges[i + 1], edges[i + 2]);
            freqs
                .iter()
                .map(|f| ((f - left) / (centre - left)).min((right - f) / (right - centre)).max(0.0) as f32 as f64)
                .collect()
        })
        .collect()
}

/// Kaldi-style log mel filter bank (25 ms frames, 10 ms hop, Povey window), mean-normalized:
/// what WeSpeaker models are trained on. `frames × 80`.
pub fn fbank(audio: &[i16]) -> Result<Vec<Vec<f32>>, String> {
    const BINS: usize = 80;
    const FFT: usize = 512;
    let (size, hop) = (RATE * 25 / 1000, RATE / 100);
    if audio.len() < size {
        return Err("the recording is too short".into());
    }
    let count = 1 + (audio.len() - size) / hop;
    let window: Vec<f64> =
        (0..size).map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (size - 1) as f64).cos()).powf(0.85)).collect();
    let filters = mel_filters(BINS, FFT);
    let mut feats: Vec<Vec<f64>> = Vec::with_capacity(count);
    for frame in 0..count {
        let samples = &audio[frame * hop..frame * hop + size];
        let mean = samples.iter().map(|&s| s as f64).sum::<f64>() / size as f64;
        let centred: Vec<f64> = samples.iter().map(|&s| s as f64 - mean).collect();
        let (mut re, mut im) = (vec![0.0; FFT], vec![0.0; FFT]);
        for i in 0..size {
            let previous = if i == 0 { centred[0] } else { centred[i - 1] };
            re[i] = (centred[i] - 0.97 * previous) * window[i];
        }
        fft(&mut re, &mut im);
        let power: Vec<f64> = (0..=FFT / 2).map(|k| re[k] * re[k] + im[k] * im[k]).collect();
        feats.push(
            filters
                .iter()
                .map(|filter| filter.iter().zip(&power).map(|(w, p)| w * p).sum::<f64>().max(f32::EPSILON as f64).ln())
                .collect(),
        );
    }
    let means: Vec<f64> = (0..BINS).map(|b| feats.iter().map(|row| row[b]).sum::<f64>() / count as f64).collect();
    Ok(feats.iter().map(|row| row.iter().zip(&means).map(|(v, m)| (v - m) as f32).collect()).collect())
}

pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    dot / (norm(a) * norm(b) + 1e-9)
}

fn norm(v: &[f32]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt()
}

fn unit(mut v: Vec<f32>) -> Vec<f32> {
    let n = norm(&v) + 1e-9;
    v.iter_mut().for_each(|x| *x /= n);
    v
}

fn round(value: f32, places: i32) -> f64 {
    let scale = 10f64.powi(places);
    (value as f64 * scale).round() / scale
}

/// Turns 16 kHz speech into a voice vector; tests give their own.
pub type Embedder = Box<dyn Fn(&[i16]) -> Result<Vec<f32>, String> + Send + Sync>;

pub struct SpeakerId {
    folder: PathBuf,
    pub model_path: PathBuf,
    print_path: PathBuf,
    pub known: f32,
    pub unsure: f32,
    embedder: Option<Embedder>,
    session: Mutex<Option<Session>>,
    voiceprint: Mutex<Option<Vec<f32>>>,
}

impl SpeakerId {
    pub fn new(data: &Path, known: f32, unsure: f32) -> Self {
        Self {
            folder: data.to_path_buf(),
            model_path: data.join("models").join(MODEL_FILE),
            print_path: data.join(PRINT_FILE),
            known,
            unsure,
            embedder: None,
            session: Mutex::new(None),
            voiceprint: Mutex::new(None),
        }
    }

    /// From `[voice] speaker_known` / `speaker_unsure`.
    pub fn from_settings(settings: &crate::config::Settings) -> Self {
        let voice = settings.raw.get("voice");
        let number = |key: &str, default: f64| voice.and_then(|v| v.get(key)).and_then(|v| v.as_float()).unwrap_or(default) as f32;
        Self::new(&settings.app.data_path(), number("speaker_known", 0.6), number("speaker_unsure", 0.45))
    }

    pub fn with_embedder(mut self, embedder: Embedder) -> Self {
        self.embedder = Some(embedder);
        self
    }

    /// What stops checking, for the user to fix; empty when ready.
    pub fn problem(&self) -> String {
        if self.embedder.is_none() && !self.model_path.is_file() {
            return "the speaker model is missing: run `jarvis voice-enroll`".into();
        }
        if !self.enrolled() {
            return "no voiceprint yet: run `jarvis voice-enroll`".into();
        }
        String::new()
    }

    /// Fetch the model once; returns its SHA-256 (shown to the user).
    pub async fn download(&self) -> Result<String, String> {
        let sha = |bytes: &[u8]| Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect::<String>();
        if self.model_path.is_file() {
            return std::fs::read(&self.model_path).map(|bytes| sha(&bytes)).map_err(|e| e.to_string());
        }
        let response = reqwest::Client::new()
            .get(MODEL_URL)
            .timeout(std::time::Duration::from_secs(300))
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|e| format!("speaker model download: {e}"))?;
        let bytes = response.bytes().await.map_err(|e| format!("speaker model download: {e}"))?;
        if bytes.len() < 1_000_000 {
            return Err("the speaker model download looks broken (too small)".into());
        }
        let folder = self.model_path.parent().unwrap_or(&self.folder);
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        let part = self.model_path.with_extension("part");
        std::fs::write(&part, &bytes).map_err(|e| e.to_string())?;
        std::fs::rename(&part, &self.model_path).map_err(|e| e.to_string())?;
        Ok(sha(&bytes))
    }

    fn embed(&self, audio: &[i16]) -> Result<Vec<f32>, String> {
        if let Some(embedder) = &self.embedder {
            return embedder(audio).map(unit);
        }
        let feats = fbank(audio)?;
        let mut session = self.session.lock().unwrap();
        if session.is_none() {
            let built = Session::builder()
                .and_then(|b| b.with_intra_threads(2))
                .and_then(|b| b.commit_from_file(&self.model_path))
                .map_err(|e| format!("speaker model: {e}"))?;
            *session = Some(built);
        }
        let session = session.as_mut().unwrap();
        let flat: Vec<f32> = feats.iter().flatten().copied().collect();
        let tensor = Tensor::from_array(([1usize, feats.len(), 80], flat)).map_err(|e| e.to_string())?;
        let name = session.inputs[0].name.clone();
        let outputs = session.run(ort::inputs![name => tensor]).map_err(|e| format!("speaker model: {e}"))?;
        let (_, data) = outputs[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        Ok(unit(data.to_vec()))
    }

    pub fn enrolled(&self) -> bool {
        self.print_path.is_file()
    }

    /// Average the sentences into the voiceprint and save it. Returns what was saved,
    /// without the vector: how alike your own sentences are (the threshold should sit below).
    pub fn enroll(&self, recordings: &[Vec<i16>]) -> Result<Value, String> {
        let usable: Vec<&Vec<i16>> = recordings.iter().filter(|r| r.len() >= MIN_SAMPLES).collect();
        if usable.len() < 3 {
            return Err("record at least 3 sentences of more than a second each".into());
        }
        let vectors = usable.iter().map(|r| self.embed(r)).collect::<Result<Vec<_>, _>>()?;
        let mut mean = vec![0f32; vectors[0].len()];
        for vector in &vectors {
            mean.iter_mut().zip(vector).for_each(|(m, v)| *m += v / vectors.len() as f32);
        }
        let mean = unit(mean);
        let scores: Vec<f32> = vectors.iter().map(|v| cosine(v, &mean)).collect();
        let lowest = scores.iter().copied().fold(f32::MAX, f32::min);
        let average = scores.iter().sum::<f32>() / scores.len() as f32;
        let summary = json!({
            "sentences": usable.len(),
            "self_min": round(lowest, 3),
            "self_mean": round(average, 3),
            "created": chrono::Utc::now().timestamp_millis() as f64 / 1000.0,
        });
        let mut data = summary.clone();
        data["vector"] = json!(mean.iter().map(|x| round(*x, 6)).collect::<Vec<_>>());
        std::fs::create_dir_all(&self.folder).map_err(|e| e.to_string())?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&self.print_path)
            .map_err(|e| e.to_string())?;
        file.write_all(data.to_string().as_bytes()).map_err(|e| e.to_string())?;
        *self.voiceprint.lock().unwrap() = Some(mean);
        Ok(summary)
    }

    /// Delete the voiceprint; false when there was none.
    pub fn forget(&self) -> bool {
        *self.voiceprint.lock().unwrap() = None;
        std::fs::remove_file(&self.print_path).is_ok()
    }

    fn voiceprint(&self) -> Option<Vec<f32>> {
        let mut cached = self.voiceprint.lock().unwrap();
        if cached.is_none() {
            let text = std::fs::read_to_string(&self.print_path).ok()?;
            let data: Value = serde_json::from_str(&text).ok()?;
            *cached = data["vector"].as_array().map(|v| v.iter().filter_map(Value::as_f64).map(|x| x as f32).collect());
        }
        cached.clone()
    }

    /// known / unsure / stranger for one utterance (16 kHz mono). Not set up: known.
    pub fn check(&self, audio: &[i16]) -> Result<Verdict, String> {
        let Some(voiceprint) = self.voiceprint() else { return Ok(Verdict { level: Level::Known, score: 1.0 }) };
        if audio.len() < MIN_SAMPLES {
            return Ok(Verdict { level: Level::Unsure, score: 0.0 }); // too short to tell
        }
        let score = cosine(&self.embed(audio)?, &voiceprint);
        let level = if score >= self.known {
            Level::Known
        } else if score >= self.unsure {
            Level::Unsure
        } else {
            Level::Stranger
        };
        Ok(Verdict { level, score })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw() -> Vec<i16> {
        let bytes = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/hey_jarvis_16k.raw")).unwrap();
        bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect()
    }

    /// The same samples through Python Jarvis's numpy fbank.
    #[test]
    fn fbank_matches_python() {
        let want: Value = serde_json::from_str(include_str!("../../tests/data/speaker_fbank.json")).unwrap();
        let start = want["start"].as_u64().unwrap() as usize;
        let samples = &raw()[start..start + want["samples"].as_u64().unwrap() as usize];
        let feats = fbank(samples).unwrap();
        assert_eq!(json!([feats.len(), feats[0].len()]), want["shape"]);
        for (row, values) in want["rows"].as_object().unwrap() {
            let got = &feats[row.parse::<usize>().unwrap()];
            for (g, w) in got.iter().zip(values.as_array().unwrap()) {
                assert!((*g as f64 - w.as_f64().unwrap()).abs() < 2e-3, "row {row}: {g} vs {w}");
            }
        }
    }

    /// A fake embedder: the loudness of each quarter, so loud and quiet voices differ.
    fn fake(data: &Path) -> SpeakerId {
        SpeakerId::new(data, 0.9, 0.5).with_embedder(Box::new(|audio: &[i16]| {
            Ok(audio.chunks(audio.len() / 4).map(|c| c.iter().map(|s| (*s as f32).abs()).sum::<f32>() + 1.0).collect())
        }))
    }

    #[test]
    fn the_owner_is_known_and_the_rest_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let ids = fake(dir.path());
        assert_eq!(ids.check(&[0; 100]).unwrap().level, Level::Known, "no voiceprint: nothing changes");
        let owner: Vec<i16> = (0..RATE * 2).map(|i| if i < RATE { 900 } else { 100 }).collect();
        assert!(ids.enroll(std::slice::from_ref(&owner)).is_err(), "too few sentences");
        let data = ids.enroll(&[owner.clone(), owner.clone(), owner.clone()]).unwrap();
        assert_eq!(data["sentences"], 3);
        assert!(data.get("vector").is_none());
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(dir.path().join(PRINT_FILE)).unwrap().permissions().mode() & 0o777, 0o600);

        let again = fake(dir.path()); // read from the file
        assert_eq!(again.check(&owner).unwrap().level, Level::Known);
        let other: Vec<i16> = (0..RATE * 2).map(|i| if i < RATE { 100 } else { 900 }).collect();
        assert_eq!(again.check(&other).unwrap().level, Level::Stranger);
        assert_eq!(again.check(&owner[..RATE / 2]).unwrap().level, Level::Unsure, "too short");
        assert!(again.forget() && !again.forget());
        assert!(!again.problem().is_empty());
    }

    #[tokio::test]
    async fn a_stranger_may_ask_only_for_time_and_weather() {
        assert!(guest_allows("run_shell"), "unchecked voice");
        SPEAKER
            .scope(Level::Stranger, async {
                assert!(guest() && guest_allows("get_weather") && !guest_allows("recall"));
            })
            .await;
        SPEAKER.scope(Level::Unsure, async { assert!(guest_allows("run_shell")) }).await;
    }
}
