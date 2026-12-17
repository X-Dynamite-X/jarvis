//! A quick first try at Arabic speech: a small FastConformer (115M, CTC) that reads a sentence
//! on the CPU in about 0.1 s, where Whisper takes about 6 s.
//!
//! It is rougher than Whisper, but knows when: each piece it writes has a probability, which is
//! low for English, noise, silence and words it misheard. Only a sentence sure from end to
//! end is used; Whisper hears the rest.
//!
//! The model is Lemura's dialect fine-tune of NVIDIA's Arabic FastConformer (both CC-BY-4.0),
//! made by `scripts/quick_stt_model.py`. The sound's features come from onnx-asr's
//! `nemo80.onnx` (MIT), built into the program.

use std::path::{Path, PathBuf};

use ort::session::Session;
use ort::value::Tensor;

static FEATURES_MODEL: &[u8] = include_bytes!("../../../models/speech/nemo80.onnx");

/// The folder in `<data>/models` with `model.int8.onnx` and `vocab.txt`.
const FOLDER: &str = "arabic-quick";
/// A sentence is used when its least sure piece is at least this probable. On made-up
/// Arabic sentences it lets 28 of 60 through; at 0.5 halved numbers ("ستة وت") passed too.
const SURE: f32 = 0.70;
/// Longer recordings go to Whisper: one unsure piece is nearly certain in them.
const LONGEST_SECONDS: usize = 20;
/// What stands for a space in front of a word.
const SPACE: char = '▁';

pub struct QuickStt {
    features: Session,
    encoder: Session,
    vocab: Vec<String>,
}

/// The text, and the probability of its least sure piece (0 when there is no text).
#[derive(Debug, PartialEq)]
pub struct Heard {
    pub text: String,
    pub surety: f32,
}

impl Heard {
    pub fn sure(&self) -> bool {
        !self.text.is_empty() && self.surety >= SURE
    }
}

pub fn folder(data: &Path) -> PathBuf {
    data.join("models").join(FOLDER)
}

/// `▁word 12` a line, in order; the last is CTC's blank.
fn read_vocab(text: &str) -> Vec<String> {
    text.lines().filter_map(|line| line.rsplit_once(' ')).map(|(piece, _)| piece.to_string()).collect()
}

/// CTC: the likeliest piece of each frame, repeats joined, blanks (the last piece) dropped.
fn decode(log_probs: &[f32], vocab: &[String]) -> Heard {
    let blank = vocab.len() - 1;
    let mut text = String::new();
    let mut surety = 1f32;
    let (mut last, mut best) = (blank, 0f32);
    for frame in log_probs.chunks_exact(vocab.len()) {
        let (piece, log_prob) = frame.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or((blank, 0.0));
        if piece != last {
            if last != blank {
                surety = surety.min(best);
            }
            if piece != blank {
                text.push_str(&vocab[piece]);
            }
            (last, best) = (piece, 0.0);
        }
        best = best.max(log_prob.exp());
    }
    if last != blank {
        surety = surety.min(best);
    }
    let text = text.replace(SPACE, " ").trim().to_string();
    let surety = if text.is_empty() { 0.0 } else { surety };
    Heard { text, surety }
}

impl QuickStt {
    /// None when the model is not in `folder`.
    pub fn load(folder: &Path) -> anyhow::Result<Option<Self>> {
        let (model, vocab) = (folder.join("model.int8.onnx"), folder.join("vocab.txt"));
        if !model.is_file() || !vocab.is_file() {
            return Ok(None);
        }
        let vocab = read_vocab(&std::fs::read_to_string(vocab)?);
        anyhow::ensure!(vocab.len() > 1, "{} has no words", folder.display());
        Ok(Some(Self {
            features: Session::builder()?.with_intra_threads(1)?.commit_from_memory(FEATURES_MODEL)?,
            encoder: Session::builder()?.with_intra_threads(4)?.commit_from_file(model)?,
            vocab,
        }))
    }

    /// What is said in `audio` (16 kHz); None when it is too long to try.
    pub fn hear(&mut self, audio: &[i16]) -> anyhow::Result<Option<Heard>> {
        if audio.is_empty() || audio.len() > LONGEST_SECONDS * super::audio::RATE as usize {
            return Ok(None);
        }
        let wave: Vec<f32> = audio.iter().map(|s| *s as f32 / 32768.0).collect();
        let length = Tensor::from_array(([1usize], vec![wave.len() as i64]))?;
        let wave = Tensor::from_array(([1usize, wave.len()], wave))?;
        let mut sound = self.features.run(ort::inputs!["waveforms" => wave, "waveforms_lens" => length])?;
        let (features, frames) = (sound.remove("features"), sound.remove("features_lens"));
        let (Some(features), Some(frames)) = (features, frames) else { anyhow::bail!("no features") };
        let outputs = self.encoder.run(ort::inputs!["audio_signal" => features, "length" => frames])?;
        let (shape, log_probs) = outputs[0].try_extract_tensor::<f32>()?;
        anyhow::ensure!(shape.last() == Some(&(self.vocab.len() as i64)), "vocab.txt is not this model's");
        Ok(Some(decode(log_probs, &self.vocab)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vocab() -> Vec<String> {
        read_vocab("▁كم 0\n▁السا 1\nعه 2\n<blk> 3\n")
    }

    /// Log probabilities in which each frame gives `p` to one piece.
    fn frames(said: &[(usize, f32)]) -> Vec<f32> {
        said.iter().flat_map(|&(piece, p)| (0..4).map(move |i| if i == piece { p.ln() } else { ((1.0 - p) / 3.0).ln() })).collect()
    }

    #[test]
    fn repeats_join_and_the_least_sure_piece_counts() {
        let heard = decode(&frames(&[(3, 0.9), (0, 0.6), (0, 0.95), (3, 0.5), (1, 0.8), (2, 0.9)]), &vocab());
        assert_eq!(heard.text, "كم الساعه");
        assert!((heard.surety - 0.8).abs() < 1e-5, "{heard:?}"); // 0.6 was the same piece as 0.95
        assert!(heard.sure());
        assert!(!decode(&frames(&[(0, 0.99), (1, 0.4)]), &vocab()).sure()); // the last piece counts too
        assert_eq!(decode(&frames(&[(0, 0.9), (3, 0.9), (0, 0.9)]), &vocab()).text, "كم كم");
    }

    #[test]
    fn silence_is_never_sure() {
        let heard = decode(&frames(&[(3, 0.99), (3, 0.99)]), &vocab());
        assert_eq!(heard, Heard { text: String::new(), surety: 0.0 });
        assert!(!heard.sure());
    }

    #[test]
    fn without_the_model_there_is_none() {
        assert!(QuickStt::load(Path::new("/nowhere")).unwrap().is_none());
    }
}
