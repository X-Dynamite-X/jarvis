//! Recording a meeting or a call, then writing down what was said and what was decided.
//!
//! The microphone and what the computer plays are recorded together through ffmpeg into
//! `<data>/meetings/<time>/audio.ogg`. When the recording ends it is transcribed piece by
//! piece with the speech-to-text of `[voice] stt_engine` ("local" keeps it on this
//! machine), and the active model writes the summary, the decisions and who does what by
//! when. The summary becomes a note; the dashboard and Telegram are told (`meeting_done`).
//!
//! An audio or video file can be written up the same way (`meeting_transcribe`).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::oneshot;

use super::notes::Notes;
use super::store::JsonFile;
use crate::events::{now, EventBus};
use crate::permissions::Risk;
use crate::quick::QuickModel;
use crate::tools::exec::{resolve_binary, safe_env};
use crate::tools::paths::resolve_path;
use crate::tools::{arg_str, schema, Registry, Tool};
use crate::voice::audio::RATE;
use crate::voice::listen::{transcribe, Ears};

/// Recordings end by themselves after this long.
const LONGEST: &str = "14400";

/// The write-up of a transcript: (title, transcript) → text.
type WriteUp = Arc<dyn Fn(String, String) -> BoxFuture<'static, Result<String, String>> + Send + Sync>;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meeting {
    pub id: String,
    pub title: String,
    pub started: f64,
    /// recording | writing | done | failed
    pub state: String,
    pub error: String,
    /// The note that holds the write-up.
    pub note: String,
}

struct Recording {
    id: String,
    title: String,
    since: Instant,
    stop: oneshot::Sender<()>,
}

pub struct Meetings {
    folder: PathBuf,
    notes: Notes,
    bus: EventBus,
    ears: Ears,
    write_up: WriteUp,
    current: Mutex<Option<Recording>>,
    /// One write-up at a time.
    desk: tokio::sync::Mutex<()>,
}

fn clock(seconds: usize) -> String {
    format!("{}:{:02}:{:02}", seconds / 3600, seconds % 3600 / 60, seconds % 60)
}

/// What a meeting is recorded from: the microphone, and what the computer plays.
const LIVE: &[&str] = &["-f", "pulse", "-i", "default", "-f", "pulse", "-i", "@DEFAULT_MONITOR@"];

/// ffmpeg mixing two `inputs` into `audio`, and the pipe its keys are typed into. The pipe
/// is taken out of the child, whose `wait` would close it.
fn recorder(inputs: &[&str], audio: &Path) -> Result<(Child, ChildStdin), String> {
    let mut child = Command::new(resolve_binary("ffmpeg"))
        .args(["-hide_banner", "-loglevel", "error"]).args(inputs)
        .args(["-filter_complex", "[0:a][1:a]amix=inputs=2:duration=longest:normalize=0", "-ac", "1", "-ar", &RATE.to_string()])
        // Written as it comes: a crash must not cost what was said before it.
        .args(["-c:a", "libopus", "-b:a", "24k", "-flush_packets", "1", "-t", LONGEST, "-y"]).arg(audio)
        .env_clear().envs(safe_env(&[]))
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).process_group(0).kill_on_drop(true)
        .spawn().map_err(|e| format!("ffmpeg is needed to record: {e}"))?;
    let keys = child.stdin.take().ok_or("ffmpeg takes no keys")?;
    Ok((child, keys))
}

/// Press q, so that ffmpeg completes the file.
async fn finish(child: &mut Child, mut keys: ChildStdin) {
    let _ = keys.write_all(b"q").await;
    if tokio::time::timeout(Duration::from_secs(10), child.wait()).await.is_err() {
        tracing::warn!("the recorder did not stop when asked");
        let _ = child.kill().await;
    }
}

impl Meetings {
    pub fn new(data: &Path, ears: Ears, notes: Notes, bus: EventBus, model: Arc<QuickModel>) -> Arc<Self> {
        let write_up: WriteUp = Arc::new(move |title, transcript| {
            let model = model.clone();
            Box::pin(async move {
                let task = format!("This is the transcript of a meeting or call (\"{title}\"), made by speech recognition: words may be misheard, and \
                    speakers are not named. In the language that is mostly spoken, write in Markdown: ## a short summary; ## decisions; \
                    ## tasks (who, what, by when); ## open questions. Use that language's words for the headings. Leave out a part that has \
                    nothing. Never invent a name, a date or a decision; mark what is unclear.");
                model.condense(&transcript, &task, 1500).await
            })
        });
        Arc::new(Self { folder: data.join("meetings"), notes, bus, ears, write_up, current: Mutex::default(), desk: tokio::sync::Mutex::default() })
    }

    fn file(&self, id: &str) -> JsonFile {
        JsonFile::new(self.folder.join(id).join("meeting.json"))
    }

    fn save(&self, meeting: &Meeting) {
        if let Err(e) = self.file(&meeting.id).write(meeting) {
            tracing::warn!("saving meeting {}: {e}", meeting.id);
        }
    }

    /// What is being recorded now.
    pub fn recording(&self) -> Option<Value> {
        self.current.lock().unwrap().as_ref().map(|r| json!({"title": r.title, "seconds": r.since.elapsed().as_secs()}))
    }

    /// The newest first.
    pub fn list(&self) -> Vec<Meeting> {
        let mut found: Vec<Meeting> = std::fs::read_dir(&self.folder).into_iter().flatten().flatten()
            .map(|e| self.file(&e.file_name().to_string_lossy()).read::<Meeting>())
            .filter(|m| !m.id.is_empty()).collect();
        found.sort_by(|a, b| b.started.total_cmp(&a.started));
        found
    }

    fn create(&self, title: &str, state: &str) -> Result<Meeting, String> {
        use std::os::unix::fs::PermissionsExt;
        let at = chrono::Local::now();
        let id = format!("{}-{}", at.format("%Y%m%d-%H%M%S"), &uuid::Uuid::new_v4().simple().to_string()[..4]);
        let title = match title.trim() { "" => format!("اجتماع {}", at.format("%Y-%m-%d %H-%M")), t => t.to_string() };
        let folder = self.folder.join(&id);
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        std::fs::set_permissions(&self.folder, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
        let meeting = Meeting { id, title, started: now(), state: state.into(), ..Meeting::default() };
        self.save(&meeting);
        Ok(meeting)
    }

    pub async fn start(self: &Arc<Self>, title: &str) -> Result<String, String> {
        if let Some(running) = self.current.lock().unwrap().as_ref() {
            return Err(format!("already recording {:?}", running.title));
        }
        // Found out now, not after an hour of talking.
        (self.ears)()?;
        let mut meeting = self.create(title, "recording")?;
        let audio = self.folder.join(&meeting.id).join("audio.ogg");
        let (mut child, keys) = recorder(LIVE, &audio)?;
        // A recording that cannot start ends within a moment.
        if let Ok(Ok(_)) = tokio::time::timeout(Duration::from_millis(1200), child.wait()).await {
            let mut why = String::new();
            if let Some(mut err) = child.stderr.take() {
                let _ = err.read_to_string(&mut why).await;
            }
            let _ = std::fs::remove_dir_all(self.folder.join(&meeting.id));
            return Err(format!("recording did not start: {}", why.lines().last().unwrap_or("unknown reason")));
        }
        let (stop, stopped) = oneshot::channel();
        *self.current.lock().unwrap() = Some(Recording { id: meeting.id.clone(), title: meeting.title.clone(), since: Instant::now(), stop });
        self.bus.publish("meeting", json!({"active": true, "title": meeting.title}));
        let (me, title) = (self.clone(), meeting.title.clone());
        tokio::spawn(async move {
            // Read so that a chatty ffmpeg never waits on a full pipe.
            let mut errors = child.stderr.take();
            let drain = tokio::spawn(async move {
                if let Some(err) = errors.as_mut() {
                    let _ = tokio::io::copy(err, &mut tokio::io::sink()).await;
                }
            });
            tokio::select! {
                _ = child.wait() => {} // four hours, or the sound server went away
                _ = stopped => finish(&mut child, keys).await,
            }
            drain.abort();
            me.current.lock().unwrap().take_if(|r| r.id == meeting.id);
            me.bus.publish("meeting", json!({"active": false, "title": meeting.title}));
            me.write(&mut meeting, &audio).await;
        });
        Ok(format!("recording {title:?} (the microphone and what the computer plays). Tell the user to let the others know they are recorded; \
            meeting_stop ends it and writes it up"))
    }

    pub fn stop(&self) -> Result<String, String> {
        let recording = self.current.lock().unwrap().take().ok_or("no meeting is being recorded")?;
        let minutes = recording.since.elapsed().as_secs() / 60;
        let _ = recording.stop.send(());
        Ok(format!("stopped {:?} after {minutes} min. The write-up is being prepared in the background and will be announced (and kept as a note)", recording.title))
    }

    /// Jarvis is ending: let ffmpeg finish the file, so it can be written up later.
    pub async fn close(&self) {
        let Some(recording) = self.current.lock().unwrap().take() else { return };
        let mut events = self.bus.subscribe();
        let _ = recording.stop.send(());
        let ended = async {
            while let Ok(event) = events.recv().await {
                if event["type"] == "meeting" && event["active"] == false {
                    break;
                }
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(5), ended).await;
    }

    /// Write up a recording that was not finished, or a file of the user's.
    fn again(self: &Arc<Self>, what: &str, title: &str) -> Result<String, String> {
        let known = self.list().into_iter().find(|m| m.id == what);
        let (mut meeting, audio) = match known {
            Some(m) if matches!(m.state.as_str(), "done") => return Err(format!("already written up: the note {:?}", m.note)),
            Some(m) if self.current.lock().unwrap().as_ref().is_some_and(|r| r.id == m.id) => return Err("it is still being recorded".into()),
            Some(m) => { let audio = self.folder.join(&m.id).join("audio.ogg"); (m, audio) }
            None => {
                let file = resolve_path(what, true)?;
                let name = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                (self.create(if title.trim().is_empty() { &name } else { title }, "writing")?, file)
            }
        };
        (self.ears)()?;
        let me = self.clone();
        let said = format!("writing up {:?} in the background; it will be announced when ready", meeting.title);
        tokio::spawn(async move { me.write(&mut meeting, &audio).await });
        Ok(said)
    }

    async fn write(&self, meeting: &mut Meeting, audio: &Path) {
        let _desk = self.desk.lock().await;
        // Asked for twice: the first one did it.
        if self.file(&meeting.id).read::<Meeting>().state == "done" {
            return;
        }
        meeting.state = "writing".into();
        self.save(meeting);
        match crate::usage::with_role("meeting", self.prepare(meeting, audio)).await {
            Ok(summary) => {
                meeting.state = "done".into();
                meeting.error.clear();
                self.save(meeting);
                self.bus.publish("meeting_done", json!({"id": meeting.id, "title": meeting.title, "state": "done", "summary": summary, "note": meeting.note}));
            }
            Err(e) => {
                tracing::warn!("meeting {}: {e}", meeting.id);
                (meeting.state, meeting.error) = ("failed".into(), e.clone());
                self.save(meeting);
                self.bus.publish("meeting_done", json!({"id": meeting.id, "title": meeting.title, "state": "failed", "error": e}));
            }
        }
    }

    async fn prepare(&self, meeting: &mut Meeting, audio: &Path) -> Result<String, String> {
        let file = self.folder.join(&meeting.id).join("transcript.txt");
        // A transcript made before (the summary failed, say) is not made twice.
        let transcript = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(_) => {
                let heard = transcribe(audio, &(self.ears)()?).await?;
                let text: String = heard.iter().map(|(at, said)| format!("[{}] {said}\n", clock(*at))).collect();
                std::fs::write(&file, &text).map_err(|e| e.to_string())?;
                text
            }
        };
        if transcript.trim().is_empty() {
            return Err("no speech was heard".into());
        }
        let summary = (self.write_up)(meeting.title.clone(), transcript).await
            .map_err(|e| format!("the transcript is ready ({}) but the summary failed: {e}", file.display()))?;
        let (note, _) = self.notes.save(&meeting.title, &format!("{summary}\n\n---\nالنص الكامل: `{}`", file.display()))?;
        meeting.note = note;
        Ok(summary)
    }

    fn status(&self) -> String {
        let mut lines = vec![];
        if let Some(r) = self.current.lock().unwrap().as_ref() {
            lines.push(format!("recording {:?} for {} min", r.title, r.since.elapsed().as_secs() / 60));
        }
        lines.extend(self.list().into_iter().take(15).map(|m| {
            let end = match m.state.as_str() { "done" => format!(" → note {:?}", m.note), "failed" => format!(": {}", m.error), _ => String::new() };
            format!("- {}  {} [{}]{end}", m.id, m.title, m.state)
        }));
        if lines.is_empty() { "no meetings recorded yet".into() } else { lines.join("\n") }
    }
}

pub fn register(meetings: &Arc<Meetings>, registry: &mut Registry) {
    let m = meetings.clone();
    registry.add(
        Tool::new("meeting_start", "Record a meeting or call (سجل الاجتماع): the microphone and what the computer plays, until meeting_stop; then it \
            is transcribed and written up (summary, decisions, tasks) by itself.",
            schema(json!({"title": {"type": "string"}}), &[]), Risk::Write,
            move |a| { let m = m.clone(); async move { m.start(&arg_str(&a, "title")).await } })
            .with_summary(|_| "تسجيل الاجتماع (الميكروفون وصوت الجهاز)".into())
            .private().tags(&["meeting"]),
    );
    let m = meetings.clone();
    registry.add(
        Tool::new("meeting_stop", "End the recording of the meeting and have it written up in the background.", schema(json!({}), &[]), Risk::Safe,
            move |_| { let m = m.clone(); async move { m.stop() } }).tags(&["meeting"]),
    );
    let m = meetings.clone();
    registry.add(
        Tool::new("meeting_list", "Whether a meeting is being recorded, and the past ones with their notes (read a write-up with note_read).",
            schema(json!({}), &[]), Risk::Read,
            move |_| { let m = m.clone(); async move { Ok(m.status()) } }).private().tags(&["meeting"]),
    );
    let m = meetings.clone();
    registry.add(
        Tool::new("meeting_transcribe", "Transcribe and write up an audio or video file (a voice note, a lecture), or a recorded meeting that was not \
            finished (its id from meeting_list). Runs in the background.",
            schema(json!({"what": {"type": "string", "description": "a file's path, or a meeting id"}, "title": {"type": "string"}}), &["what"]),
            Risk::Safe,
            move |a: Value| { let m = m.clone(); async move { m.again(arg_str(&a, "what").trim(), &arg_str(&a, "title")) } })
            .private().tags(&["meeting", "file"]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(seconds: usize, loud: i16) -> Vec<i16> {
        (0..RATE as usize * seconds).map(|i| if i / 20 % 2 == 0 { loud } else { -loud }).collect()
    }

    fn meetings(dir: &Path) -> Arc<Meetings> {
        let ears: Ears = Arc::new(|| Ok(Arc::new(|audio: Vec<i16>| Box::pin(async move { Ok(format!("{} seconds of talk", audio.len() / RATE as usize)) }))));
        let write_up: WriteUp = Arc::new(|title, transcript| Box::pin(async move { Ok(format!("## {title}\n{} lines", transcript.lines().count())) }));
        Arc::new(Meetings { folder: dir.join("meetings"), notes: Notes::new(dir.join("notes")), bus: EventBus::new(), ears, write_up,
            current: Mutex::default(), desk: tokio::sync::Mutex::default() })
    }

    #[tokio::test]
    async fn a_recording_is_complete_when_stopped() {
        if crate::tools::exec::which("ffmpeg").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("audio.ogg");
        let tones = ["-re", "-f", "lavfi", "-i", "sine=frequency=300", "-re", "-f", "lavfi", "-i", "sine=frequency=500"];
        let (mut child, keys) = recorder(&tones, &audio).unwrap();
        // As `start` does: waiting must not cost the keys.
        assert!(tokio::time::timeout(Duration::from_millis(2500), child.wait()).await.is_err());
        let asked = Instant::now();
        finish(&mut child, keys).await;
        assert!(asked.elapsed() < Duration::from_secs(5), "stopped by q, not killed");
        let hear: crate::voice::listen::Hear = Arc::new(|sound| Box::pin(async move { Ok(format!("{}", sound.len() / RATE as usize)) }));
        let heard = transcribe(&audio, &hear).await.unwrap();
        assert!(heard[0].1.parse::<usize>().unwrap() >= 1, "{heard:?}");
    }

    #[tokio::test]
    async fn a_file_is_written_up_into_a_note() {
        if crate::tools::exec::which("ffmpeg").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let m = meetings(dir.path());
        // Talk, a silent minute and a half, talk again.
        let sound = [tone(70, 3000), vec![0; RATE as usize * 90], tone(5, 3000)].concat();
        let file = dir.path().join("lecture.wav");
        std::fs::write(&file, crate::voice::stt::wav_bytes(&sound)).unwrap();
        let mut events = m.bus.subscribe();
        m.again(&file.display().to_string(), "محاضرة").unwrap();
        let done = loop {
            let event = tokio::time::timeout(Duration::from_secs(30), events.recv()).await.unwrap().unwrap();
            if event["type"] == "meeting_done" { break event; }
        };
        assert_eq!(done["state"], "done", "{done}");
        assert!(m.notes.read("محاضرة").unwrap().contains("## محاضرة"));
        let meeting = &m.list()[0];
        assert_eq!((meeting.state.as_str(), meeting.note.as_str()), ("done", "محاضرة"));
        let text = std::fs::read_to_string(m.folder.join(&meeting.id).join("transcript.txt")).unwrap();
        assert!(text.starts_with("[0:00:00] ") && text.contains("[0:02:"), "{text}");
        assert!(m.stop().is_err());
        assert!(m.again(&meeting.id, "").unwrap_err().contains("already"));
    }
}
