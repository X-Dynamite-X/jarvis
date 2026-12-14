//! Frames from the webcam, read through ffmpeg and mirrored, so a hand moving right moves
//! right on the screen too.
//!
//! A reader thread keeps only the newest frame: when tracking falls behind, old frames are
//! dropped instead of piling up as lag.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use anyhow::{bail, Context};

pub struct Frame {
    pub width: usize,
    pub height: usize,
    /// Rows of RGB bytes, top to bottom.
    pub rgb: Vec<u8>,
}

impl Frame {
    /// The colour at (x, y) as 0..1 floats, black outside the frame. Bilinear.
    pub fn sample(&self, x: f32, y: f32) -> [f32; 3] {
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let mut out = [0.0; 3];
        for (dx, dy, weight) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
            let (px, py) = (x0 + dx, y0 + dy);
            if weight == 0.0 || px < 0 || py < 0 || px >= self.width as i64 || py >= self.height as i64 {
                continue;
            }
            let at = (py as usize * self.width + px as usize) * 3;
            for (channel, value) in out.iter_mut().enumerate() {
                *value += weight * f32::from(self.rgb[at + channel]) / 255.0;
            }
        }
        out
    }
}

#[derive(Default)]
struct Latest {
    frame: Option<Frame>,
    ended: Option<String>,
}

pub struct Camera {
    child: Child,
    latest: Arc<(Mutex<Latest>, Condvar)>,
}

impl Camera {
    pub fn open(device: &str, width: usize, height: usize) -> anyhow::Result<Self> {
        let size = format!("{width}x{height}");
        let mut child = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-f", "v4l2", "-input_format", "mjpeg", "-video_size", &size, "-i", device])
            .args(["-vf", "hflip", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("ffmpeg is needed for the camera (sudo apt install ffmpeg)")?;
        let mut stdout = child.stdout.take().context("ffmpeg gave no output")?;
        let mut stderr = child.stderr.take().context("ffmpeg gave no errors pipe")?;
        let latest: Arc<(Mutex<Latest>, Condvar)> = Arc::default();
        let shared = latest.clone();
        std::thread::Builder::new().name("gesture-camera".into()).spawn(move || {
            let mut bytes = vec![0u8; width * height * 3];
            let why = loop {
                if let Err(e) = stdout.read_exact(&mut bytes) {
                    let mut said = String::new();
                    let _ = stderr.read_to_string(&mut said);
                    break said.lines().last().map_or_else(|| e.to_string(), str::to_string);
                }
                let (lock, ready) = &*shared;
                lock.lock().unwrap().frame = Some(Frame { width, height, rgb: bytes.clone() });
                ready.notify_one();
            };
            let (lock, ready) = &*shared;
            lock.lock().unwrap().ended = Some(why);
            ready.notify_one();
        })?;
        Ok(Self { child, latest })
    }

    /// The newest frame not yet taken, waiting up to `wait` for one.
    pub fn next(&self, wait: Duration) -> anyhow::Result<Option<Frame>> {
        let (lock, ready) = &*self.latest;
        let mut latest = lock.lock().unwrap();
        if latest.frame.is_none() && latest.ended.is_none() {
            latest = ready.wait_timeout(latest, wait).unwrap().0;
        }
        if let Some(frame) = latest.frame.take() {
            return Ok(Some(frame));
        }
        if let Some(why) = &latest.ended {
            bail!("the camera stopped: {why}");
        }
        Ok(None)
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampling_blends_neighbours_and_is_black_outside() {
        let frame = Frame { width: 2, height: 1, rgb: vec![0, 0, 0, 255, 255, 255] };
        assert_eq!(frame.sample(0.0, 0.0), [0.0; 3]);
        assert_eq!(frame.sample(1.0, 0.0), [1.0; 3]);
        assert!((frame.sample(0.5, 0.0)[0] - 0.5).abs() < 1e-6);
        assert_eq!(frame.sample(-5.0, 0.0), [0.0; 3]);
        assert_eq!(frame.sample(0.0, 3.0), [0.0; 3]);
    }
}
