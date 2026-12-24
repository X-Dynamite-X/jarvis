use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::studio::tests::{settings as studio_settings, studio};

const FIXED: &str = "<file path=\"main.gd\">\n```gdscript\nextends Node2D\n# fixed\n```\n</file>";

/// A stand-in for Godot: the game is broken while main.gd says "broken", frozen while it
/// says "still"; else it runs and moves. Pictures are copied from the project.
const ENGINE: &str = r#"#!/bin/sh
case "$*" in
*--import*) exit 0 ;;
*--export-release*) for last; do :; done; echo game > "$last"; exit 0 ;;
*--script*)
  grep -q broken main.gd && printf 'SCRIPT ERROR: Parse Error: Bad word.\n          at: GDScript::reload (res://main.gd:3)\n' >&2
  moved=true; grep -q still main.gd && moved=false
  for i in 0 1 2; do cp icon.png /out/$i.png; done
  echo "JARVIS {\"moved\":$moved,\"keys\":[\"jump\"],\"nodes\":3}" ;;
*) grep -q broken main.gd && printf 'SCRIPT ERROR: Oops.\n   at: go (res://main.gd:9)\n' >&2; exit 0 ;;
esac
"#;

struct Stage {
    games: Arc<Games>,
    asked: Arc<Mutex<Vec<String>>>,
    _dir: tempfile::TempDir,
}

/// Games whose model gives these answers in turn (the last one again and again), and whose eye says these.
fn stage(answers: &[&str], eyes: &[&str]) -> Option<Stage> {
    if ["bwrap", "xvfb-run", "git"].iter().any(|p| exec::which(p).is_none()) {
        return None;
    }
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let mut settings = studio_settings(dir.path());
    let engine = dir.path().join("godot/godot");
    std::fs::create_dir_all(dir.path().join("godot/templates")).unwrap();
    std::fs::write(dir.path().join("godot/templates/linux_release.x86_64"), "").unwrap();
    std::fs::write(&engine, ENGINE).unwrap();
    std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).unwrap();
    settings.games.engine = engine.display().to_string();
    settings.games.folder = dir.path().join("my games").display().to_string();
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let speaker = |said: &[&str], asked: &Arc<Mutex<Vec<String>>>| {
        let (said, at, asked) = (said.iter().map(|s| s.to_string()).collect::<Vec<_>>(), AtomicUsize::new(0), asked.clone());
        move |question: String| {
            asked.lock().unwrap().push(question);
            said[at.fetch_add(1, Ordering::SeqCst).min(said.len() - 1)].clone()
        }
    };
    let (mind, eye) = (speaker(answers, &asked), speaker(eyes, &asked));
    let crew = Crew {
        mind: Arc::new(move |question, _| Box::pin(std::future::ready(Ok(mind(question))))),
        eye: Arc::new(move |file, question| {
            assert!(file.is_file());
            Box::pin(std::future::ready(Ok(eye(question))))
        }),
    };
    let agent: Agent = Arc::new(|name, folder, prompt| Box::pin(async move {
        assert!(prompt.contains("current folder"));
        std::fs::write(folder.join("main.gd"), format!("extends Node2D # {name}\n")).map_err(|e| e.to_string())?;
        // An agent that takes its time, when the wish says so.
        if prompt.contains("slowly") {
            std::future::pending::<()>().await;
        }
        Ok("done".into())
    }));
    let games = Games::new(&settings, crew, agent, studio(settings.clone()), EventBus::new());
    Some(Stage { games, asked, _dir: dir })
}

impl Stage {
    async fn new_game(&self, title: &str) -> (Game, PathBuf) {
        let game = self.games.create(title, Kind::TwoD).await.unwrap();
        let path = self.games.path(&game);
        image::RgbImage::new(8, 8).save(path.join("icon.png")).unwrap();
        (game, path)
    }

    async fn ended(&self, id: &str) -> Game {
        for _ in 0..600 {
            let game = self.games.get(id).unwrap();
            if game.state != State::Working {
                return game;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("never ended: {:?}", self.games.get(id));
    }
}

fn main_gd(path: &Path) -> String {
    std::fs::read_to_string(path.join("main.gd")).unwrap()
}

#[test]
fn only_faults_of_the_game_are_told() {
    let said = "WARNING: Could not set V-Sync mode.\n     at: set_use_vsync (platform/x11.cpp:372)\n\
        ERROR: Node not found: \"Nope\" (relative to \"/root/Main\").\n   at: get_node (scene/main/node.cpp:1993)\n   GDScript backtrace (most recent call first):\n       [0] go (res://main.gd:52)\n\
        SCRIPT ERROR: Parse Error: Bad.\n          at: GDScript::reload (res://player.gd:34)\n\
        SCRIPT ERROR: Parse Error: Bad.\n          at: GDScript::reload (res://player.gd:34)\n\
        ERROR: 3 resources still in use at exit.\n   at: clear (core/io/resource.cpp:810)\n\
        ERROR: Failed to load script \"res://main.gd\" with error \"Parse error\".\n   at: load (modules/gdscript.cpp:50)";
    assert_eq!(engine::problems(said), [
        "res://main.gd:52: Node not found: \"Nope\" (relative to \"/root/Main\").",
        "res://player.gd:34: Parse Error: Bad.",
        "Failed to load script \"res://main.gd\" with error \"Parse error\".",
    ]);
}

#[test]
fn a_model_writes_only_in_its_game() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    std::fs::create_dir(&game).unwrap();
    assert_eq!(writer::take(&game, &format!("Sure!\n{FIXED}\n<file path=\"res://levels/one.gd\">\nextends Node\n</file>")).unwrap(), ["main.gd", "levels/one.gd"]);
    assert_eq!(main_gd(&game), "extends Node2D\n# fixed\n");
    for name in ["../out.gd", "/etc/x.gd", ".git/config.txt", "a/../../b.gd", "run.sh", "addons/x/plugin.gd", "res:///tmp/x.gd"] {
        assert!(writer::take(&game, &format!("<file path=\"{name}\">\nx\n</file>")).is_err(), "{name}");
    }
    std::os::unix::fs::symlink(dir.path(), game.join("link")).unwrap();
    assert!(writer::take(&game, "<file path=\"link/out.gd\">\nx\n</file>").is_err() && !dir.path().join("out.gd").exists());
    assert!(writer::take(&game, "I cannot").is_err());
    std::fs::write(game.join("bullet.gd"), "extends Area2D\n").unwrap();
    std::fs::write(game.join("player.gd"), "extends Node\n\tvar b := Bullet.new()\n").unwrap();
    let mend = Task { kind: Kind::TwoD, wish: "fly", before: &[], assets: &[], problems: &[
        "res://player.gd:2: Parse Error: Identifier \"Bullet\" not declared in the current scope.".into(), "res://gone.gd:9: Resource file not found: res://a.png".into()] };
    let told = mend.for_agent(&game);
    assert!(told.contains("The line: `var b := Bullet.new()`. Write `class_name Bullet` as the first line of bullet.gd.") && told.contains("no such file"), "{told}");
    let task = Task { kind: Kind::TwoD, wish: "fly", before: &[], assets: &[], problems: &["main.gd:3: Bad".into()] };
    let question = task.for_model(&game).unwrap();
    assert!(question.contains("<file path=\"levels/one.gd\">") && question.contains("main.gd:3: Bad") && !question.contains("link/"));
}

#[tokio::test]
async fn a_game_is_written_tried_and_mended_until_it_works() {
    let broken = "<file path=\"main.gd\">\nbroken\n</file>";
    let still = "<file path=\"main.gd\">\nstill\n</file>";
    let Some(stage) = stage(&["no files here", broken, still, FIXED], &["BAD: the player is hidden", "OK"]) else { return };
    let (game, path) = stage.new_game("لعبة القفز!").await;
    assert_eq!((game.folder.as_str(), game.state, game.versions.len()), ("لعبة-القفز", State::Ready, 1));
    assert!(std::fs::read_to_string(path.join("project.godot")).unwrap().contains("config/name=\"لعبة القفز!\""));
    stage.games.make("", "a frog that jumps", "").unwrap();
    assert!(stage.games.make("", "another", "").is_err() && stage.games.remove(&game.id).is_err());
    let made = stage.ended(&game.id).await;
    assert_eq!((made.state, made.error.as_str(), made.unseen, made.doubt.as_str()), (State::Ready, "", false, ""));
    assert_eq!((made.versions.len(), made.versions[1].wish.as_str(), made.report.keys.len()), (2, "a frog that jumps", 1));
    assert!(stage.games.picture(&game.id, 2).is_some() && stage.games.picture(&game.id, 3).is_none());
    let asked = stage.asked.lock().unwrap().join("\n=====\n");
    for told in ["could not be used", "res://main.gd:3: Parse Error: Bad word.", "nothing on the screen changed", "the player is hidden"] {
        assert!(asked.contains(told), "{told}");
    }

    // Back to the beginning; and no further.
    assert!(main_gd(&path).contains("fixed"));
    let back = stage.games.undo("").await.unwrap();
    assert!(main_gd(&path).contains("add_platform") && back.versions.len() == 1);
    assert!(stage.games.undo("").await.is_err());
    let file = stage.games.export("", Target::Linux).await.unwrap();
    assert!(file.is_file() && stage.games.get("").unwrap().exports["linux"].ends_with("game.x86_64"));
}

#[tokio::test]
async fn it_gives_up_after_enough_tries_and_the_old_game_comes_back() {
    let Some(stage) = stage(&["<file path=\"main.gd\">\nbroken\n</file>"], &["OK"]) else { return };
    let (game, path) = stage.new_game("x").await;
    stage.games.make(&game.id, "a wish", "").unwrap();
    let failed = stage.ended(&game.id).await;
    assert!(failed.state == State::Failed && failed.error.contains("Bad word") && failed.wish == "a wish");
    assert_eq!(stage.asked.lock().unwrap().len(), MOST_TRIES);
    // Playing it tells what breaks.
    let back = stage.games.undo(&game.id).await.unwrap();
    assert!(back.state == State::Ready && back.versions.len() == 1 && main_gd(&path).contains("add_platform"));
}

#[tokio::test]
async fn an_agent_writes_and_can_be_stopped() {
    let Some(stage) = stage(&[FIXED], &["nonsense"]) else { return };
    let (game, path) = stage.new_game("x").await;
    assert!(stage.games.make(&game.id, "a wish", "nobody").is_err());
    stage.games.make(&game.id, "a wish", "claude").unwrap();
    let made = stage.ended(&game.id).await;
    assert!(made.state == State::Ready && made.unseen && made.writer == "claude" && main_gd(&path).contains("# claude"));
    stage.games.make(&game.id, "slowly please", "").unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    stage.games.stop(&game.id).unwrap();
    let stopped = stage.ended(&game.id).await;
    assert!(stopped.state == State::Stopped && stopped.wish == "slowly please" && stopped.error.is_empty());
    assert!(stage.games.stop(&game.id).is_err());
    assert_eq!(stage.games.most_usd("claude"), Some(0.75 * MOST_TRIES as f64));
}

#[tokio::test]
async fn the_tool_asks_before_money_is_spent() {
    let Some(stage) = stage(&[FIXED], &["OK"]) else { return };
    let mut registry = crate::tools::Registry::new(crate::permissions::PermissionManager::new("balanced", None, 1.0).unwrap(), None);
    tools::register(&stage.games, &mut registry);
    let tool = registry.tool("game").unwrap();
    let risk = |args: Value| (tool.assess)(&args).risk;
    assert_eq!(risk(json!({"action": "new", "wish": "x"})), crate::permissions::Risk::Safe);
    assert_eq!(risk(json!({"action": "new", "wish": "x", "writer": "claude"})), crate::permissions::Risk::Write);
    assert!((tool.summary.as_ref().unwrap())(&json!({"action": "new", "wish": "x", "writer": "claude"})).contains("3.75$"));
    let (game, _) = stage.new_game("x").await;
    stage.games.update(&game.id, |g| g.writer = "opencode".into()).unwrap();
    assert_eq!(risk(json!({"action": "change", "wish": "x"})), crate::permissions::Risk::Write);
    assert_eq!(risk(json!({"action": "play"})), crate::permissions::Risk::Safe);
}

/// The real Godot, when it is installed: cargo test -- --ignored real_godot
#[tokio::test]
#[ignore]
async fn real_godot_runs_both_beginnings_and_exports_them() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Engine::new(crate::config::GamesConfig::default().engine_path());
    assert_eq!(engine.missing(), None);
    for kind in [Kind::TwoD, Kind::ThreeD] {
        let project = dir.path().join(kind.folder());
        std::fs::create_dir(&project).unwrap();
        for file in START.get_dir(kind.folder()).unwrap().files() {
            std::fs::write(project.join(file.path().file_name().unwrap()), file.contents()).unwrap();
        }
        let report = engine.check(&project, &dir.path().join("pictures")).await.unwrap();
        assert_eq!((report.problems.len(), report.moved, report.keys.len()), (0, true, 5), "{report:?}");
        for target in [Target::Linux, Target::Web] {
            let file = engine.export(&project, target, &dir.path().join("out")).await.unwrap();
            assert!(file.is_file());
        }
        // Neither the network nor your files are there.
        std::fs::write(project.join("main.gd"), format!("extends Node\nfunc _ready():\n\tif DirAccess.dir_exists_absolute({:?}) or IP.get_local_addresses().size() > 2:\n\t\tpush_error(\"out\")\n\tif FileAccess.open(\"res://main.gd\", FileAccess.WRITE) != null:\n\t\tpush_error(\"written\")\n", dirs::home_dir().unwrap())).unwrap();
        std::fs::write(project.join("main.tscn"), include_str!("start/2d/main.tscn").replace("Node2D", "Node")).unwrap();
        let report = engine.check(&project, &dir.path().join("pictures")).await.unwrap();
        assert!(report.problems.is_empty(), "{report:?}");
        std::fs::write(project.join("main.gd"), "extends Node\nfunc _ready():\n\twhile true:\n\t\tpass\n").unwrap();
        let report = engine.check(&project, &dir.path().join("pictures")).await.unwrap();
        assert!(report.problems[0].contains("froze"), "{report:?}");
    }
}
