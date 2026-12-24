//! Speech to text of a whole recording: a meeting, a lecture, a voice note.

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

use futures::future::BoxFuture;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::audio::{rms, RATE};
use super::stt::Transcriber;
use crate::config::Settings;
use crate::tools::exec::{resolve_binary, safe_env};

/// Speech is transcribed in pieces of about a minute, cut where it is quiet.
const PIECE: usize = RATE as usize * 60;
const LOOK_BACK: usize = RATE as usize * 12;
const QUIET: usize = RATE as usize / 5;
/// Softer than this over a whole piece is silence, not speech.
const SILENCE: f32 = 0.002;

/// Speech to text of one piece.
pub type Hear = Arc<dyn Fn(Vec<i16>) -> BoxFuture<'static, Result<String, String>> + Send + Sync>;
/// Makes a `Hear` per recording (the speech model is large and is let go afterwards), or
/// says why it cannot listen.
pub type Ears = Arc<dyn Fn() -> Result<Hear, String> + Send + Sync>;

/// The engine of `[voice] stt_engine`.
pub fn ears(settings: &Settings, data: &Path) -> Ears {
    let engine = super::pipeline::voice_str(settings, "stt_engine");
    let data = data.to_path_buf();
    Arc::new(move || {
        let stt = Arc::new(Transcriber::new(&engine, &data, 1));
        let problem = stt.problem();
        if !problem.is_empty() {
            return Err(problem);
        }
        Ok(Arc::new(move |audio| {
            let stt = stt.clone();
            Box::pin(async move { stt.transcribe(audio, None, String::new()).await.map(|(text, _)| text).map_err(|e| e.to_string()) })
        }))
    })
}

/// Where to cut `audio`: at the quietest moment near its end.
fn quiet_cut(audio: &[i16]) -> usize {
    let from = audio.len().saturating_sub(LOOK_BACK);
    let quietest = (from..audio.len().saturating_sub(QUIET)).step_by(QUIET / 2)
        .min_by(|a, b| rms(&audio[*a..*a + QUIET]).total_cmp(&rms(&audio[*b..*b + QUIET])));
    quietest.map_or(audio.len(), |at| at + QUIET / 2)
}

/// Fill `audio` up to one piece; false when the sound has ended.
async fn fill(audio: &mut Vec<i16>, sound: &mut (impl AsyncReadExt + Unpin)) -> std::io::Result<bool> {
    let mut bytes = vec![0u8; PIECE.saturating_sub(audio.len()) * 2];
    let mut filled = 0;
    while filled < bytes.len() {
        match sound.read(&mut bytes[filled..]).await? {
            0 => break,
            n => filled += n,
        }
    }
    audio.extend(bytes[..filled].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
    Ok(filled == bytes.len())
}

/// Read `file` (audio or video) through ffmpeg: what is said, with the second it starts at.
pub async fn transcribe(file: &Path, hear: &Hear) -> Result<Vec<(usize, String)>, String> {
    let mut child = Command::new(resolve_binary("ffmpeg"))
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"]).arg(file)
        .args(["-vn", "-ac", "1", "-ar", &RATE.to_string(), "-f", "s16le", "-"])
        .env_clear().envs(safe_env(&[]))
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true)
        .spawn().map_err(|e| format!("ffmpeg: {e}"))?;
    let mut sound = child.stdout.take().ok_or("ffmpeg gave no output")?;
    let (mut audio, mut done, mut heard) = (vec![], 0, vec![]);
    let mut more = true;
    while more {
        more = fill(&mut audio, &mut sound).await.map_err(|e| e.to_string())?;
        let cut = if more { quiet_cut(&audio) } else { audio.len() };
        let rest = audio.split_off(cut);
        let piece = std::mem::replace(&mut audio, rest);
        let at = done / RATE as usize;
        done += piece.len();
        if rms(&piece) < SILENCE {
            continue;
        }
        let said = hear(piece).await?;
        if !said.trim().is_empty() {
            heard.push((at, said.trim().to_string()));
        }
    }
    let _ = child.wait().await;
    if done == 0 {
        return Err("there is no sound in it".into());
    }
    Ok(heard)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cut_where_it_is_quiet() {
        let mut audio: Vec<i16> = (0..PIECE).map(|i| if i / 20 % 2 == 0 { 3000 } else { -3000 }).collect();
        let pause = RATE as usize * 53;
        audio[pause..pause + RATE as usize].fill(0);
        let cut = quiet_cut(&audio);
        assert!((pause..pause + RATE as usize).contains(&cut), "{cut}");
        assert_eq!(quiet_cut(&[]), 0);
    }
}
