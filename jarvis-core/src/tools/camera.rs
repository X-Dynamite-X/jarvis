//! One look through the webcam: "what am I holding?", "how do I look?".
//!
//! The camera is on for about a second, only when asked. The picture goes to the vision
//! model the conversation uses and is not kept.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::exec::run;
use super::screen::{picture_for_vision, vision_describe, CurrentModelFn};
use super::{arg_str, schema, Registry, Tool};
use crate::config::Settings;
use crate::permissions::Risk;
use crate::providers::Catalog;

/// Frames let go first: a webcam starts dark until its exposure settles.
const SETTLE_FRAMES: &str = "25";

/// The webcam everything uses: `[gestures] camera`.
pub fn device(settings: &Settings) -> String {
    settings.raw.get("gestures").and_then(|g| g.get("camera")).and_then(|c| c.as_str()).unwrap_or("/dev/video0").to_string()
}

/// Take one picture (as others see you, not mirrored) into a file of its own folder, which
/// is gone when the folder handle is dropped.
pub async fn snapshot(device: &str) -> Result<(tempfile::TempDir, PathBuf), String> {
    if !Path::new(device).exists() {
        return Err(format!("no camera at {device}"));
    }
    let folder = tempfile::tempdir().map_err(|e| e.to_string())?;
    let file = folder.path().join("camera.jpg");
    let argv: Vec<String> = ["ffmpeg", "-hide_banner", "-loglevel", "error", "-f", "v4l2", "-input_format", "mjpeg", "-video_size", "1280x720", "-i", device,
        "-frames:v", SETTLE_FRAMES, "-update", "1", "-q:v", "3", "-y", &file.display().to_string()].map(String::from).to_vec();
    let out = run(&argv, Duration::from_secs(20), None, None, None).await;
    if file.metadata().is_ok_and(|m| m.len() > 0) {
        return Ok((folder, file));
    }
    let why = out.stderr.lines().last().unwrap_or("no picture").to_string();
    Err(if why.to_lowercase().contains("busy") {
        "another program is using the camera (gesture mode, the guard, or a call): stop it first".into()
    } else {
        format!("the camera gave no picture: {why}")
    })
}

pub fn register(registry: &mut Registry, settings: &Settings, catalog: Arc<Catalog>, model: CurrentModelFn) {
    let device = device(settings);
    registry.add(
        Tool::new("camera_look", "Take one picture with the webcam and look at it: the user, what they hold or show, the room (انظر إلي، شو بإيدي). \
            Only when the user asks to be seen or shows something; for the screen use screen_look.",
            schema(json!({"question": {"type": "string", "description": "what to find out"}}), &[]),
            Risk::Write,
            move |args| {
                let (device, catalog, model) = (device.clone(), catalog.clone(), model.clone());
                async move {
                    let (_folder, file) = snapshot(&device).await?;
                    let picture = picture_for_vision(&file).await?;
                    let question = match arg_str(&args, "question").trim() { "" => "Describe what the webcam sees.".to_string(), q => q.to_string() };
                    vision_describe(&catalog, || model(), &picture, &question, "A picture just taken with the user's webcam.").await
                }
            })
            .private()
            .untrusted()
            .with_summary(|_| "التقاط صورة من الكاميرا والنظر إليها".into())
            .tags(&["screen", "vision"]),
    );
}
