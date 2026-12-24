use std::path::Path;

use super::super::sound::tests::sound_settings;
use super::super::tests::studio;
use super::*;

const PLAN: &str = r#"Here it is: {"title": "الثعلب", "style": "cinematic", "shape": "wide", "music": "calm oud", "shots": [
  {"scene": "a red fox wakes up", "motion": "it lifts its head", "seconds": 2, "say": "صباح الخير", "effect": "birds", "picture": "stolen"},
  {"scene": "a red fox drinks", "motion": "it laps water", "seconds": 2, "say": "", "effect": ""}, {"scene": " "}]} Enjoy!"#;

/// A director whose model answers `said` (then PLAN) and whose eye answers from `eyes`,
/// then always "OK". What both were asked is kept.
fn director(folder: &Path, said: &[&str], eyes: &[&str]) -> (Arc<Director>, Arc<Mutex<Vec<String>>>) {
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let speaker = |answers: &[&str], then: &'static str, asked: &Arc<Mutex<Vec<String>>>| {
        let answers = Mutex::new(answers.iter().rev().map(|a| a.to_string()).collect::<Vec<_>>());
        let asked = asked.clone();
        move |question: String| {
            asked.lock().unwrap().push(question);
            answers.lock().unwrap().pop().unwrap_or(then.into())
        }
    };
    let (mind, eye) = (speaker(said, PLAN, &asked), speaker(eyes, "OK", &asked));
    let crew = Crew {
        mind: Arc::new(move |question, _| Box::pin(std::future::ready(Ok(mind(question))))),
        eye: Arc::new(move |file, question| {
            assert!(file.is_file());
            Box::pin(std::future::ready(Ok(eye(question))))
        }),
    };
    (Director::new(studio(sound_settings(folder)), crew), asked)
}

async fn ended(director: &Director, id: &str) -> Project {
    for _ in 0..1200 {
        let project = director.get(id).unwrap();
        if project.state != State::Working {
            return project;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the film never ended: {:?}", director.get(id));
}

fn no_ffmpeg() -> bool {
    crate::tools::exec::which("ffmpeg").is_none()
}

#[test]
fn a_plan_is_read_whatever_is_around_it() {
    let plan = read_plan(PLAN).unwrap();
    assert_eq!((plan.shots.len(), plan.title.as_str(), plan.shots[0].picture.as_ref()), (2, "الثعلب", None));
    let odd = read_plan(r#"{"style": "ugly", "shots": [{"scene": "x", "seconds": 900}]}"#).unwrap();
    assert_eq!((odd.style.as_str(), odd.shape.as_str(), odd.shots[0].seconds), ("cinematic", "wide", 12.0));
    assert!(read_plan("I cannot").is_err() && read_plan("{\"shots\": []}").is_err());
    assert_eq!(verdict("**OK** fine"), Some(Ok(())));
    assert_eq!(verdict("BAD: five legs"), Some(Err("five legs".into())));
    assert_eq!(verdict("صورة جميلة"), None);
}

#[tokio::test]
async fn one_wish_becomes_a_film_with_sound_and_what_is_wrong_is_drawn_again() {
    if no_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (director, asked) = director(dir.path(), &["no idea"], &["BAD: five legs"]);
    let draft = director.plan("فيلم عن ثعلب", false).await.unwrap();
    assert_eq!((draft.state, draft.shots.len(), draft.sure), (State::Draft, 2, false));
    assert!(draft.expected > 2.0 * CLIP_GUESS && director.studio.jobs().is_empty());
    director.start(&draft.id).unwrap();
    assert!(director.start(&draft.id).is_err() && director.remove(&draft.id).is_err());
    let film = ended(&director, &draft.id).await;
    assert_eq!((film.state, film.error.as_str()), (State::Done, ""));
    assert!(film.shots.iter().all(|s| s.picture.is_some() && s.clip.is_some() && s.doubt.is_empty()), "{film:?}");
    assert!(film.shots[0].voice.is_some() && film.shots[0].noise.is_some() && film.shots[1].voice.is_none() && film.tune.is_some());
    let studio = &director.studio;
    let result = studio.library.get(film.result.as_deref().unwrap()).unwrap();
    assert_eq!(result.parent, film.film);
    // Two pictures and the one drawn again.
    let pictures: Vec<_> = studio.library.all().into_iter().filter(|p| p.video.is_none()).collect();
    assert_eq!(pictures.len(), 3);
    assert!(pictures.iter().any(|p| p.prompt.contains("correct this: five legs")));
    assert!(asked.lock().unwrap().iter().any(|q| q.contains("three moments")));

    // One shot anew: the other stays as it is.
    assert!(director.start(&film.id).is_err());
    assert!(director.redo(&film.id, 3, "").await.is_err() && director.redo(&film.id, 0, "").await.is_err());
    let changed = director.redo(&film.id, 2, "").await.unwrap();
    assert_eq!((changed.state, changed.shots[1].clip.as_ref(), changed.sure), (State::Stopped, None, true));
    director.start(&film.id).unwrap();
    let again = ended(&director, &film.id).await;
    assert_eq!((again.state, &again.shots[0]), (State::Done, &film.shots[0]));
    assert!(again.shots[1].clip != film.shots[1].clip && again.result != film.result);
    director.remove(&film.id).unwrap();
    assert!(director.all().is_empty());
    studio.close();
}

#[tokio::test]
async fn a_film_that_is_stopped_goes_on_and_one_that_lost_its_sounds_is_still_made() {
    if no_ffmpeg() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let plan = r#"{"music": "bad tune", "shots": [{"scene": "a hill", "seconds": 2, "say": "mute"}, {"scene": "slow river", "seconds": 2}]}"#;
    let (director, _) = director(dir.path(), &[plan, PLAN], &["a hill"]);
    let draft = director.plan("a hill", true).await.unwrap();
    director.start(&draft.id).unwrap();
    for _ in 0..400 {
        if director.get(&draft.id).unwrap().step == "picture 2" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    director.stop(&draft.id).unwrap();
    let stopped = ended(&director, &draft.id).await;
    assert_eq!((stopped.state, stopped.step.as_str()), (State::Stopped, ""));
    assert!(stopped.shots[0].picture.is_some() && stopped.shots[0].doubt.contains("no narration") && stopped.shots[0].unseen, "{stopped:?}");
    assert!(director.stop(&draft.id).is_err());

    // The slow one is made quick, then it goes on.
    director.update(&draft.id, |p| p.shots[1].scene = "a river".into()).unwrap();
    director.start(&draft.id).unwrap();
    let film = ended(&director, &draft.id).await;
    assert_eq!((film.state, film.shots[0].picture.as_ref()), (State::Done, stopped.shots[0].picture.as_ref()));
    assert!(film.error.contains("no music") && film.result == film.film && film.shots[1].clip.is_none(), "{film:?}");
    director.studio.close();
}

#[tokio::test]
async fn a_draft_is_changed_and_wrong_wishes_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (director, asked) = director(dir.path(), &[], &[]);
    assert!(director.plan(" ", false).await.is_err());
    let draft = director.plan("a fox", true).await.unwrap();
    assert!(director.revise(&draft.id, "").await.is_err());
    director.revise("latest", "add snow").await.unwrap();
    let last = asked.lock().unwrap().last().cloned().unwrap();
    assert!(last.contains("add snow") && last.contains("a red fox drinks"));
    // Cut off by a restart: it waits for your word.
    director.update(&draft.id, |p| p.state = State::Working).unwrap();
    let crew = Crew { mind: director.crew.mind.clone(), eye: director.crew.eye.clone() };
    let after = Director::new(director.studio.clone(), crew);
    assert_eq!(after.get(&draft.id).unwrap().state, State::Stopped);
    assert!(after.revise(&draft.id, "x").await.is_err());
    assert!(after.start("nothing").is_err());
}
