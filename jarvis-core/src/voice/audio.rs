//! Microphone and speaker through PipeWire/PulseAudio's own tools (`parec`, `pacat`),
//! so no audio library or header package is needed. 16 kHz mono int16 in 80 ms frames
//! for the microphone; any rate out. `PULSE_SOURCE`/`PULSE_SINK` (echo cancellation) and
//! `[voice] input_device` / `output_device` choose the devices.

use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::mpsc;

pub const RATE: u32 = 16_000;
pub const BLOCK_MS: u32 = 80;
pub const BLOCK: usize = (RATE * BLOCK_MS / 1000) as usize; // 1280 samples

fn device_args(device: &str) -> Vec<String> {
    if device.trim().is_empty() { vec![] } else { vec![format!("--device={}", device.trim())] }
}

/// How loud Jarvis speaks, in percent of the clip: its own voice, not the computer's volume.
static SPEAKING: AtomicU32 = AtomicU32::new(100);

pub fn set_speaking_volume(percent: u32) {
    SPEAKING.store(percent.min(100), Ordering::Relaxed);
}

pub fn speaking_volume() -> u32 {
    SPEAKING.load(Ordering::Relaxed)
}

/// `pacat` counts 65536 as the clip's own loudness.
fn pacat_volume(percent: u32) -> String {
    format!("--volume={}", 65_536 * percent.min(100) / 100)
}

fn spawn_pacat(rate: u32, device: &str) -> std::io::Result<Child> {
    Command::new(crate::tools::exec::resolve_binary("pacat"))
        .args(["--raw", "--format=s16le", "--channels=1", &format!("--rate={rate}"), "--latency-msec=60"])
        .arg(pacat_volume(speaking_volume()))
        .args(device_args(device))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
}

/// Keeps incoming PCM byte chunks aligned to 2-byte `s16le` sample frames.
fn align_s16le_chunk(carry: &mut Option<u8>, chunk: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(chunk.len() + usize::from(carry.is_some()));
    if let Some(prev) = carry.take() {
        out.push(prev);
    }
    out.extend_from_slice(chunk);
    if out.len() % 2 == 1 {
        *carry = out.pop();
    }
    out
}

/// A running microphone: frames arrive on `frames` until it is dropped or stopped.
pub struct Mic {
    child: Child,
    pub frames: mpsc::Receiver<Vec<i16>>,
}

impl Mic {
    pub fn start(device: &str) -> std::io::Result<Self> {
        let mut command = Command::new(crate::tools::exec::resolve_binary("parec"));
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
    playing: Arc<AtomicBool>,
    interrupted: Arc<AtomicBool>,
}

/// Incremental `pacat` playback stream for real-time PCM synthesis.
pub struct PlayerStream {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    carry: Option<u8>,
    current: Arc<Mutex<Option<u32>>>,
    playing: Arc<AtomicBool>,
    interrupted: Arc<AtomicBool>,
}

impl PlayerStream {
    /// Writes raw `s16le` PCM bytes to the active `pacat` pipe, preserving 2-byte framing.
    pub async fn write_pcm_bytes(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if bytes.is_empty() && self.carry.is_none() {
            return Ok(());
        }
        let aligned = align_s16le_chunk(&mut self.carry, bytes);
        if aligned.is_empty() {
            return Ok(());
        }
        let Some(stdin) = self.stdin.as_mut() else {
            return if self.interrupted.load(Ordering::Relaxed) {
                Ok(())
            } else {
                Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "pacat stdin already closed"))
            };
        };
        match stdin.write_all(&aligned).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe && self.interrupted.load(Ordering::Relaxed) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Closes stdin so `pacat` drains queued audio and checks its exit status.
    pub async fn finish(mut self) -> std::io::Result<()> {
        drop(self.stdin.take());
        let child = self.child.take();
        let pid = child.as_ref().and_then(|c| c.id());
        let output = if let Some(child) = child {
            child.wait_with_output().await?
        } else {
            self.playing.store(false, Ordering::Relaxed);
            return Ok(());
        };
        self.playing.store(false, Ordering::Relaxed);
        let mut current = self.current.lock().unwrap();
        if *current == pid {
            *current = None;
        }
        drop(current);
        if !output.status.success() && !self.interrupted.load(Ordering::Relaxed) {
            let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(std::io::Error::other(if err.is_empty() {
                format!("pacat failed ({})", output.status)
            } else {
                format!("pacat failed ({}): {err}", output.status)
            }));
        }
        Ok(())
    }
}

impl Drop for PlayerStream {
    fn drop(&mut self) {
        drop(self.stdin.take());
        self.playing.store(false, Ordering::Relaxed);
        if let Some(pid) = self.child.as_ref().and_then(|c| c.id()) {
            let mut current = self.current.lock().unwrap();
            if *current == Some(pid) {
                *current = None;
            }
        }
    }
}

impl Player {
    pub fn new(device: &str) -> Self {
        Self { device: device.to_string(), ..Default::default() }
    }

    pub fn playing(&self) -> bool {
        self.playing.load(Ordering::Relaxed)
    }

    /// Starts a streaming `pacat` process, stopping any currently playing clip first.
    pub fn start_stream(&self, rate: u32) -> std::io::Result<PlayerStream> {
        self.stop();
        self.interrupted.store(false, Ordering::Relaxed);
        let mut child = match spawn_pacat(rate, &self.device) {
            Ok(c) => c,
            Err(err) if !self.device.trim().is_empty() => {
                tracing::warn!("pacat failed on device {:?} ({err}); retrying system default sink", self.device);
                spawn_pacat(rate, "")?
            }
            Err(err) => return Err(err),
        };
        let stdin = child.stdin.take();
        *self.current.lock().unwrap() = child.id();
        self.playing.store(true, Ordering::Relaxed);
        Ok(PlayerStream {
            child: Some(child),
            stdin,
            carry: None,
            current: self.current.clone(),
            playing: self.playing.clone(),
            interrupted: self.interrupted.clone(),
        })
    }

    async fn play_with_device(&self, bytes: &[u8], rate: u32, device: &str) -> std::io::Result<()> {
        self.stop();
        self.interrupted.store(false, Ordering::Relaxed);
        let mut child = spawn_pacat(rate, device)?;
        let pid = child.id();
        *self.current.lock().unwrap() = pid;
        self.playing.store(true, Ordering::Relaxed);
        let write_res = if let Some(mut stdin) = child.stdin.take() {
            let res = stdin.write_all(bytes).await;
            drop(stdin); // end of clip: pacat drains and exits
            res
        } else {
            Ok(())
        };
        let output = child.wait_with_output().await?;
        self.playing.store(false, Ordering::Relaxed);
        let mut current = self.current.lock().unwrap();
        if *current == pid {
            *current = None;
        }
        drop(current);
        if self.interrupted.load(Ordering::Relaxed) {
            return Ok(());
        }
        if let Err(err) = write_res {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(std::io::Error::other(if stderr.is_empty() {
                format!("pacat write failed: {err}")
            } else {
                format!("pacat write failed: {err} ({stderr})")
            }));
        }
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(std::io::Error::other(if stderr.is_empty() {
                format!("pacat failed ({})", output.status)
            } else {
                format!("pacat failed ({}): {stderr}", output.status)
            }));
        }
        Ok(())
    }

    pub async fn play(&self, samples: &[i16], rate: u32) -> std::io::Result<()> {
        if samples.is_empty() {
            return Ok(());
        }
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        match self.play_with_device(&bytes, rate, &self.device).await {
            Ok(()) => Ok(()),
            Err(err) if !self.device.trim().is_empty() && !self.interrupted.load(Ordering::Relaxed) => {
                tracing::warn!("playback on {:?} failed ({err}); retrying system default sink", self.device);
                self.play_with_device(&bytes, rate, "").await
            }
            Err(err) => Err(err),
        }
    }

    pub fn stop(&self) {
        self.interrupted.store(true, Ordering::Relaxed);
        self.playing.store(false, Ordering::Relaxed);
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
        let Ok(out) = Command::new(crate::tools::exec::resolve_binary("pactl")).args(["list", "short", kind]).output().await else { return vec![] };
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
    fn speaking_volume_is_pacats() {
        assert_eq!(pacat_volume(100), "--volume=65536");
        assert_eq!(pacat_volume(50), "--volume=32768");
        assert_eq!(pacat_volume(250), "--volume=65536", "never louder than the clip");
    }

    #[test]
    fn helpers() {
        assert_eq!(resample(&[0, 100, 200, 300], 2, 1), vec![0, 200]);
        assert!(rms(&[16384; 10]) > 0.49);
        assert_eq!(chime().len(), 1760);
        assert!(device_args("").is_empty());
    }

    #[test]
    fn align_s16le_preserves_odd_chunk_boundaries() {
        let mut carry = None;
        let a = align_s16le_chunk(&mut carry, &[1, 2, 3]);
        assert_eq!(a, vec![1, 2]);
        assert_eq!(carry, Some(3));
        let b = align_s16le_chunk(&mut carry, &[4, 5, 6]);
        assert_eq!(b, vec![3, 4, 5, 6]);
        assert_eq!(carry, None);
    }
}
