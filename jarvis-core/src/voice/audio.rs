//! Microphone and speaker through PipeWire/PulseAudio's own tools (`parec`, `pacat`),
//! so no audio library or header package is needed. 16 kHz mono int16 in 80 ms frames
//! for the microphone; any rate out. `PULSE_SOURCE`/`PULSE_SINK` (echo cancellation) and
//! `[voice] input_device` / `output_device` choose the devices.

use std::process::Stdio;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

pub const RATE: u32 = 16_000;
pub const BLOCK_MS: u32 = 80;
pub const BLOCK: usize = (RATE * BLOCK_MS / 1000) as usize; // 1280 samples

fn device_args(device: &str) -> Vec<String> {
    if device.trim().is_empty() { vec![] } else { vec![format!("--device={}", device.trim())] }
}

/// A running microphone: frames arrive on `frames` until it is dropped or stopped.
pub struct Mic {
    child: Child,
    pub frames: mpsc::Receiver<Vec<i16>>,
}

impl Mic {
    pub fn start(device: &str) -> std::io::Result<Self> {
        let mut command = Command::new("parec");
        command
            .args(["--raw", "--format=s16le", "--rate=16000", "--channels=1", "--latency-msec=40"])
            .args(device_args(device))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn()?;
        let mut out = child.stdout.take().ok_or_else(|| std::io::Error::other("no microphone pipe"))?;
        let (tx, frames) = mpsc::channel(128);
        tokio::spawn(async move {
            let mut buffer = vec![0u8; BLOCK * 2];
            loop {
                if out.read_exact(&mut buffer).await.is_err() {
                    break;
                }
                let frame: Vec<i16> = buffer.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
                // A slow reader loses the oldest audio, never blocks the microphone.
                if tx.try_send(frame).is_err() && tx.is_closed() {
                    break;
                }
            }
        });
        Ok(Self { child, frames })
    }

    /// Drop what was captured so far (e.g. our own voice after speaking).
    pub fn flush(&mut self) {
        while self.frames.try_recv().is_ok() {}
    }

    pub async fn stop(mut self) {
        let _ = self.child.kill().await;
    }
}

/// Plays clips one at a time; `stop()` cuts the current one at once.
#[derive(Clone, Default)]
pub struct Player {
    current: Arc<Mutex<Option<u32>>>,
    pub device: String,
    playing: Arc<std::sync::atomic::AtomicBool>,
}

impl Player {
    pub fn new(device: &str) -> Self {
        Self { device: device.to_string(), ..Default::default() }
    }

    pub fn playing(&self) -> bool {
        self.playing.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub async fn play(&self, samples: &[i16], rate: u32) -> std::io::Result<()> {
        if samples.is_empty() {
            return Ok(());
        }
        let mut child = Command::new("pacat")
            .args(["--raw", "--format=s16le", "--channels=1", &format!("--rate={rate}"), "--latency-msec=60"])
            .args(device_args(&self.device))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        *self.current.lock().unwrap() = child.id();
        self.playing.store(true, std::sync::atomic::Ordering::Relaxed);
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&bytes).await;
            drop(stdin); // end of clip: pacat drains and exits
        }
        let _ = child.wait().await;
        self.playing.store(false, std::sync::atomic::Ordering::Relaxed);
        *self.current.lock().unwrap() = None;
        Ok(())
    }

    pub fn stop(&self) {
        if let Some(pid) = self.current.lock().unwrap().take() {
            // SAFETY: only sends a signal to the pacat we started.
            unsafe {
                libc::kill(pid as i32, libc::SIGKILL);
            }
        }
    }
}

/// Input and output devices, as the dashboard lists them: `index` is the PipeWire/Pulse
/// name (what `[voice] input_device` / `output_device` take), `inputs`/`outputs` the
/// channel counts.
pub async fn list_devices() -> serde_json::Value {
    async fn names(kind: &str, input: bool) -> Vec<serde_json::Value> {
        let Ok(out) = Command::new("pactl").args(["list", "short", kind]).output().await else { return vec![] };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                let cols: Vec<&str> = line.split('\t').collect();
                if cols.len() < 4 || cols[1].ends_with(".monitor") {
                    return None;
                }
                let channels = cols[3].split_whitespace().find_map(|w| w.strip_suffix("ch").and_then(|n| n.parse::<u32>().ok())).unwrap_or(2);
                let rate = cols[3].split_whitespace().find_map(|w| w.strip_suffix("Hz").and_then(|n| n.parse::<u32>().ok())).unwrap_or(48_000);
                Some(serde_json::json!({
                    "index": cols[1], "name": cols[1],
                    "inputs": if input { channels } else { 0 }, "outputs": if input { 0 } else { channels },
                    "default_samplerate": rate,
                }))
            })
            .collect()
    }
    let mut all = names("sources", true).await;
    all.extend(names("sinks", false).await);
    serde_json::Value::Array(all)
}

/// Linear resampling (speech quality; the engines' native rate is used when possible).
pub fn resample(samples: &[i16], from: u32, to: u32) -> Vec<i16> {
    if from == to || samples.is_empty() {
        return samples.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let n = (samples.len() as f64 / ratio) as usize;
    (0..n)
        .map(|i| {
            let pos = i as f64 * ratio;
            let j = pos as usize;
            let frac = pos - j as f64;
            let a = samples[j] as f64;
            let b = *samples.get(j + 1).unwrap_or(&samples[j]) as f64;
            (a + (b - a) * frac) as i16
        })
        .collect()
}

pub fn rms(frame: &[i16]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let sum: f64 = frame.iter().map(|s| (*s as f64 / 32768.0).powi(2)).sum();
    (sum / frame.len() as f64).sqrt() as f32
}

/// A short rising tone that says "I'm listening" (no speech engine involved).
pub fn chime() -> Vec<i16> {
    let rate = 16_000.0;
    (0..(rate * 0.11) as usize)
        .map(|i| {
            let t = i as f32 / rate;
            (0.12 * (2.0 * std::f32::consts::PI * (660.0 + 660.0 * t) * t).sin() * 32767.0) as i16
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(resample(&[0, 100, 200, 300], 2, 1), vec![0, 200]);
        assert!(rms(&[16384; 10]) > 0.49);
        assert_eq!(chime().len(), 1760);
        assert!(device_args("").is_empty());
    }
}
