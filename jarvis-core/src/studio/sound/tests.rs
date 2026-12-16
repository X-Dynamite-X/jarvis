use super::super::tests::{over, settings, studio, tone};
use super::*;
use crate::studio::{library as pictures, FilmOrder};

/// Stand-ins for the programs: a tone with silence around it, as long as asked; "bad"
/// fails, "slow" never ends. What they were told is written down beside the studio.
const FAKE: &str = r#"#!/usr/bin/env python3
import json, os, subprocess, sys, time
args = sys.argv[1:]
take = lambda name: args[args.index(name) + 1]
me = os.path.basename(sys.argv[0])
def tone(seconds, to):
    half = max(0.3, float(seconds) - 1)
    subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "sine=f=300:d=%f" % half, "-af", "volume=0.2,adelay=300,apad=pad_dur=0.7", to], check=True)
if me == "sa3-generate":
    prompt, seconds, out = take("--prompt"), take("--duration"), take("--out")
else:
    asked = take("--request")
    request = json.load(open(asked))
    prompt, seconds = request["caption"], request["duration"]
    out = asked[:-len("0.json")] + "00.wav"
    request["models"] = sorted(os.listdir(take("--models")))
with open(os.path.join(os.path.dirname(sys.argv[0]), "told.txt"), "a") as f:
    f.write(json.dumps({"program": me, "args": args, "request": request if me != "sa3-generate" else None, "gentle": os.environ.get("GGML_VK_MAX_NODES_PER_SUBMIT")}) + "\n")
if "bad" in prompt:
    print("[E] error: no luck", flush=True); sys.exit(3)
print("  step 1/8  t=1.0", flush=True)
if "slow" in prompt:
    time.sleep(60)
if me == "ace-lm":
    json.dump(request, open(asked[:-len(".json")] + "0.json", "w"))
else:
    tone(seconds, out)
"#;

/// Settings with the fake programs and a card for each, "band" (music) and "noise" (effects).
pub fn sound_settings(folder: &Path) -> crate::config::Settings {
    let mut settings = settings(folder);
    let source = folder.join("sounds.py");
    std::fs::write(&source, FAKE).unwrap();
    for name in ["ace-lm", "ace-synth", "sa3-generate"] {
        // See `settings`: a file this program wrote itself may not run at once.
        assert!(std::process::Command::new("install").args(["-m", "755"]).arg(&source).arg(folder.join(name)).status().unwrap().success());
    }
    settings.studio.acestep = folder.to_string_lossy().into();
    settings.studio.sa3 = folder.join("sa3-generate").to_string_lossy().into();
    let card = |id: &str, program: Program, work: &str| {
        let files: serde_json::Map<String, Value> = program.parts().iter().map(|part| (part.to_string(), json!(format!("{id}-{part}.gguf")))).collect();
        for file in files.values() {
            std::fs::write(folder.join("files").join(file.as_str().unwrap()), b"x").unwrap();
        }
        json!({"id": id, "name": id, "engine": program, "makes": [work], "files": files, "steps": 8,
               "seconds": 3, "min_seconds": 2, "max_seconds": 20, "memory_gb": 0.5})
    };
    let saved = json!({"models": [card("band", Program::Acestep, "music"), card("noise", Program::Sa3, "effect")],
                       "chosen": {"music": "band", "effect": "noise"}});
    std::fs::write(folder.join("studio/sound_models.json"), saved.to_string()).unwrap();
    settings
}

fn sounds(folder: &Path) -> Option<Arc<Studio>> {
    crate::tools::exec::which("ffmpeg")?;
    Some(studio(sound_settings(folder)))
}

fn told(folder: &Path) -> Vec<Value> {
    std::fs::read_to_string(folder.join("told.txt")).unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

async fn made(studio: &Arc<Studio>, order: SoundOrder) -> Sound {
    let job = studio.start_sound(order).unwrap();
    let job = over(studio, &job.id).await;
    assert_eq!((job.state, job.error.as_str()), ("done", ""));
    studio.sounds.get(job.sound.as_deref().unwrap()).unwrap()
}

#[tokio::test]
async fn music_effects_and_voices_are_made_tidy() {
    let dir = tempfile::tempdir().unwrap();
    let Some(studio) = sounds(dir.path()) else { return };
    assert_eq!(studio.estimate_sound(&SoundOrder::new(Work::Effect, "rain")).unwrap(), None);
    let rain = made(&studio, SoundOrder { seconds: Some(2.0), ..SoundOrder::new(Work::Effect, "--out rain") }).await;
    // Asked a second longer; the silence at both ends is gone.
    assert!((rain.length - 2.0).abs() < 0.1, "{}", rain.length);
    assert!(studio.estimate_sound(&SoundOrder::new(Work::Effect, "rain")).unwrap().unwrap() > 0.0);
    let song = made(&studio, SoundOrder { lyrics: "يا ليل".into(), ..SoundOrder::new(Work::Music, "oud") }).await;
    assert_eq!((song.work, song.lyrics.as_str(), song.model.as_str()), (Some(Work::Music), "يا ليل", "band"));
    let voice = made(&studio, SoundOrder { voice: "msa.f1".into(), ..SoundOrder::new(Work::Voice, "مرحبا") }).await;
    assert!((voice.length - 1.0).abs() < 0.1 && voice.model.contains("msa.f1"));
    // Each as loud as the others at its loudest.
    assert_eq!(mix::tidy(&studio.sounds.file(&rain.id).unwrap(), &dir.path().join("again.flac"), None).await.map(|s| s > 1.0), Ok(true));

    let told = told(dir.path());
    assert!(told.iter().all(|t| t["gentle"] == "4"));
    let effect = told[0]["args"].as_array().unwrap();
    assert!(effect.contains(&json!("out rain")) && effect.contains(&json!("3.00")), "{effect:?}");
    let request = &told[1]["request"];
    assert_eq!((&request["vocal_language"], &request["synth_model"], &request["use_cot_caption"]), (&json!("ar"), &json!("band-dit.gguf"), &json!(false)));
    assert_eq!(request["models"], json!(["band-dit.gguf", "band-embedding.gguf", "band-lm.gguf", "band-vae.gguf"]));
    studio.sounds.remove(&rain.id).unwrap();
    assert!(studio.sounds.file(&rain.id).is_none() && studio.sounds.remove(&rain.id).is_err());
}

#[tokio::test]
async fn a_sound_that_fails_or_is_stopped_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let Some(studio) = sounds(dir.path()) else { return };
    let bad = studio.start_sound(SoundOrder::new(Work::Music, "bad")).unwrap();
    let bad = over(&studio, &bad.id).await;
    assert!(bad.state == "failed" && bad.error.contains("no luck"), "{bad:?}");
    let slow = studio.start_sound(SoundOrder::new(Work::Effect, "slow")).unwrap();
    // A voice does not wait for it.
    made(&studio, SoundOrder::new(Work::Voice, "hello")).await;
    let mute = studio.start_sound(SoundOrder::new(Work::Voice, "mute")).unwrap();
    assert_eq!(over(&studio, &mute.id).await.state, "failed");
    for _ in 0..100 {
        if studio.jobs().iter().any(|j| j.id == slow.id && j.done == Some(1)) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(studio.cancel(Some(&slow.id)), 1);
    assert_eq!(over(&studio, &slow.id).await.state, "cancelled");
    let left = std::fs::read_dir(dir.path().join("studio")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("making"));
    assert_eq!(left.count(), 0);
}

#[tokio::test]
async fn sounds_are_laid_under_a_video_that_stays_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let Some(studio) = sounds(dir.path()) else { return };
    let picture = studio.bring(pictures::png(&image::RgbImage::new(64, 64)).unwrap()).await.unwrap();
    let film = studio.start_film(FilmOrder { parts: vec![picture.id.clone()], seconds: Some(3.0), size: Some(256), ..Default::default() }).unwrap();
    let film = over(&studio, &film.id).await.picture.unwrap();
    let mine = studio.bring_sound(tone(), "bell.wav").await.unwrap();
    assert_eq!((mine.work, mine.prompt.as_str()), (None, "bell.wav"));
    assert!(studio.bring_sound(b"no sound".to_vec(), "x").await.is_err());
    let voice = made(&studio, SoundOrder::new(Work::Voice, "hello")).await;
    let rain = made(&studio, SoundOrder::new(Work::Effect, "rain")).await;

    let track = |sound: &Sound, at| TrackOrder { sound: sound.id.clone(), at, ..Default::default() };
    let tracks = vec![TrackOrder { repeat: true, fade: true, ..track(&mine, 0.0) }, track(&voice, 1.0), track(&rain, 0.5)];
    let order = MixOrder { video: film.clone(), tracks, keep: true };
    let job = studio.start_mix(order.clone()).unwrap();
    let job = over(&studio, &job.id).await;
    assert_eq!((job.state, job.error.as_str()), ("done", ""));
    let mixed = job.picture.unwrap();
    assert_eq!(studio.library.get(&mixed).unwrap().parent.as_deref(), Some(film.as_str()));
    let file = studio.library.video_file(&mixed).unwrap();
    assert!((mix::length(&file).await.unwrap() - 3.0).abs() < 0.15);
    assert!(!mix::has_sound(&studio.library.video_file(&film).unwrap()).await);
    // Once more over the sound it has now.
    let again = studio.start_mix(MixOrder { video: mixed, tracks: vec![track(&rain, 0.0)], keep: true }).unwrap();
    assert_eq!(over(&studio, &again.id).await.state, "done");

    let wrong = |change: &dyn Fn(&mut MixOrder)| {
        let mut order = order.clone();
        change(&mut order);
        studio.start_mix(order).unwrap_err()
    };
    assert!(wrong(&|o| o.video = picture.id.clone()).contains("choose a video"));
    assert!(wrong(&|o| o.tracks.clear()).contains("choose the sounds"));
    assert!(wrong(&|o| o.tracks[0].sound = "../x".into()).contains("no such sound"));
    assert!(wrong(&|o| o.tracks[2].at = 9.0).contains("after the end"));
    assert!(wrong(&|o| o.tracks[1].at = 2.6).contains("narration ends"));
}

#[tokio::test]
async fn wrong_sounds_are_refused_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let Some(studio) = sounds(dir.path()) else { return };
    let wrong = |order| studio.start_sound(order).unwrap_err();
    assert!(wrong(SoundOrder::new(Work::Music, " ")).contains("describe"));
    assert!(wrong(SoundOrder { seconds: Some(500.0), ..SoundOrder::new(Work::Music, "x") }).contains("0.5 to 20"));
    assert!(wrong(SoundOrder { model: "noise".into(), ..SoundOrder::new(Work::Music, "x") }).contains("cannot make music"));
    assert!(wrong(SoundOrder { lyrics: "la".into(), ..SoundOrder::new(Work::Effect, "x") }).contains("cannot sing"));
    assert!(wrong(SoundOrder { voice: "nobody.x1".into(), ..SoundOrder::new(Work::Voice, "x") }).contains("no such voice"));
    assert!(studio.jobs().is_empty());
}
