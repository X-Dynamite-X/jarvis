//! "Hey Jarvis" detection: openWakeWord's three ONNX models, streamed exactly as its
//! Python package does (mel spectrogram of the last 80 ms + 30 ms context → embedding of
//! the last 76 mel frames → the wake model on the last 16 embeddings). The models are
//! built into the program; the wake-word model is CC BY-NC-SA (personal use).

use std::collections::VecDeque;

use ort::session::Session;
use ort::value::Tensor;

use super::audio::BLOCK;

static MELSPEC: &[u8] = include_bytes!("../../../models/openwakeword/melspectrogram.onnx");
static EMBEDDING: &[u8] = include_bytes!("../../../models/openwakeword/embedding_model.onnx");
static HEY_JARVIS: &[u8] = include_bytes!("../../../models/openwakeword/hey_jarvis_v0.1.onnx");

const MEL_BINS: usize = 32;
const MEL_WINDOW: usize = 76;
const MEL_MAX: usize = 970;
const FEATURES: usize = 96;
const FEATURE_WINDOW: usize = 16;
const FEATURE_MAX: usize = 120;

pub struct WakeWord {
    melspec: Session,
    embedding: Session,
    model: Session,
    raw: VecDeque<i16>,
    mel: Vec<[f32; MEL_BINS]>,
    features: Vec<[f32; FEATURES]>,
    predictions: usize,
}

fn session(bytes: &[u8]) -> anyhow::Result<Session> {
    Ok(Session::builder()?.with_intra_threads(1)?.commit_from_memory(bytes)?)
}

impl WakeWord {
    pub fn new() -> anyhow::Result<Self> {
        let mut wake = Self {
            melspec: session(MELSPEC)?,
            embedding: session(EMBEDDING)?,
            model: session(HEY_JARVIS)?,
            raw: VecDeque::with_capacity(16_000 * 10),
            mel: vec![[1.0; MEL_BINS]; MEL_WINDOW],
            features: vec![],
            predictions: 0,
        };
        // Like openWakeWord: start from the embeddings of a few seconds of noise.
        let mut seed = 0x2545F4914F6CDD1Du64;
        let noise: Vec<i16> = (0..16_000 * 4)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                ((seed % 2000) as i32 - 1000) as i16
            })
            .collect();
        let mel = wake.melspectrogram(&noise)?;
        for start in (0..mel.len()).step_by(8) {
            if start + MEL_WINDOW <= mel.len() {
                let embedding = wake.embed(&mel[start..start + MEL_WINDOW])?;
                wake.features.push(embedding);
            }
        }
        Ok(wake)
    }

    fn melspectrogram(&mut self, samples: &[i16]) -> anyhow::Result<Vec<[f32; MEL_BINS]>> {
        let input: Vec<f32> = samples.iter().map(|s| *s as f32).collect();
        let tensor = Tensor::from_array(([1usize, input.len()], input))?;
        let outputs = self.melspec.run(ort::inputs!["input" => tensor])?;
        let (_, data) = outputs[0].try_extract_tensor::<f32>()?;
        Ok(data.chunks_exact(MEL_BINS).map(|row| std::array::from_fn(|i| row[i] / 10.0 + 2.0)).collect())
    }

    fn embed(&mut self, window: &[[f32; MEL_BINS]]) -> anyhow::Result<[f32; FEATURES]> {
        let flat: Vec<f32> = window.iter().flatten().copied().collect();
        let tensor = Tensor::from_array(([1usize, MEL_WINDOW, MEL_BINS, 1], flat))?;
        let outputs = self.embedding.run(ort::inputs!["input_1" => tensor])?;
        let (_, data) = outputs[0].try_extract_tensor::<f32>()?;
        Ok(std::array::from_fn(|i| data[i]))
    }

    /// Score one 80 ms frame (1280 samples at 16 kHz): 0…1.
    pub fn score(&mut self, frame: &[i16]) -> anyhow::Result<f32> {
        if frame.len() != BLOCK {
            return Ok(0.0);
        }
        self.raw.extend(frame.iter().copied());
        while self.raw.len() > 16_000 * 10 {
            self.raw.pop_front();
        }
        let take = (BLOCK + 480).min(self.raw.len());
        let recent: Vec<i16> = self.raw.iter().skip(self.raw.len() - take).copied().collect();
        let new_mel = self.melspectrogram(&recent)?;
        self.mel.extend(new_mel);
        if self.mel.len() > MEL_MAX {
            let cut = self.mel.len() - MEL_MAX;
            self.mel.drain(..cut);
        }
        let window: Vec<[f32; MEL_BINS]> = self.mel[self.mel.len() - MEL_WINDOW..].to_vec();
        let embedding = self.embed(&window)?;
        self.features.push(embedding);
        if self.features.len() > FEATURE_MAX {
            let cut = self.features.len() - FEATURE_MAX;
            self.features.drain(..cut);
        }
        let flat: Vec<f32> = self.features[self.features.len() - FEATURE_WINDOW..].iter().flatten().copied().collect();
        let tensor = Tensor::from_array(([1usize, FEATURE_WINDOW, FEATURES], flat))?;
        let name = self.model.inputs[0].name.clone();
        let outputs = self.model.run(ort::inputs![name => tensor])?;
        let (_, data) = outputs[0].try_extract_tensor::<f32>()?;
        self.predictions += 1;
        // openWakeWord reports 0 for the first five frames while it warms up.
        Ok(if self.predictions <= 5 { 0.0 } else { data[0] })
    }
}

/// Frames of 80 ms above the threshold, one after the other, that make a wake.
pub const WAKE_FRAMES: u32 = 2;
/// After a turn, the wake word is not heard for this many frames (1.5 s): the end of
/// Jarvis's own reply, or the same "Hey Jarvis" said a second time, wakes nothing.
pub const REST_FRAMES: u32 = 19;

/// Turns frame scores into wakes: one loud frame alone is not enough.
pub struct WakeGate {
    needed: u32,
    run: u32,
    resting: u32,
}

impl WakeGate {
    pub fn new(needed: u32) -> Self {
        Self { needed: needed.max(1), run: 0, resting: 0 }
    }

    /// One frame's score: true when this frame completes a wake.
    pub fn heard(&mut self, score: f32, threshold: f32) -> bool {
        if self.resting > 0 {
            self.resting -= 1;
            self.run = 0;
            return false;
        }
        self.run = if score >= threshold { self.run + 1 } else { 0 };
        if self.run < self.needed {
            return false;
        }
        self.rest();
        true
    }

    /// Hear nothing for a moment.
    pub fn rest(&mut self) {
        (self.resting, self.run) = (REST_FRAMES, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_loud_frame_is_not_a_wake() {
        let mut gate = WakeGate::new(WAKE_FRAMES);
        let wakes = |gate: &mut WakeGate, scores: &[f32]| scores.iter().filter(|s| gate.heard(**s, 0.55)).count();
        assert_eq!(wakes(&mut gate, &[0.1, 0.9, 0.2, 0.8, 0.1]), 0);
        assert_eq!(wakes(&mut gate, &[0.65, 0.97, 1.0, 1.0, 1.0]), 1, "a real wake, counted once");
        gate.rest();
        assert_eq!(wakes(&mut gate, &[0.9; REST_FRAMES as usize]), 0, "resting");
        assert_eq!(wakes(&mut gate, &[0.9, 0.9]), 1);
    }

    /// The same recording scored by openWakeWord's Python package (frame by frame).
    #[test]
    fn same_as_openwakeword() {
        let raw = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/hey_jarvis_16k.raw")).unwrap();
        let audio: Vec<i16> = raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let want: Vec<f32> = serde_json::from_str(include_str!("../../tests/data/hey_jarvis_scores.json")).unwrap();
        let mut wake = WakeWord::new().unwrap();
        let got: Vec<f32> = audio.chunks(BLOCK).map(|f| wake.score(f).unwrap()).collect();
        assert_eq!(got.len(), want.len());
        let peak = |s: &[f32]| s.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(i, v)| (i, *v)).unwrap();
        let (gi, gv) = peak(&got);
        let (wi, wv) = peak(&want);
        assert!(gv > 0.9 && (gi as i64 - wi as i64).abs() <= 1, "rust {gi}:{gv} python {wi}:{wv}");
        // After the noise-seeded start (2 s of silence), frame scores agree closely.
        for i in 25..got.len() {
            assert!((got[i] - want[i]).abs() < 0.05, "frame {i}: rust {} python {}", got[i], want[i]);
        }
    }
}
