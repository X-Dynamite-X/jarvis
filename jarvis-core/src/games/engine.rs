//! Godot, and the box it runs in. A game's code was written by a model: it never sees your
//! files nor the network, whether Jarvis tries the game, you play it or you open the editor.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::tools::exec;

/// Plays a game and takes pictures of it.
const PROBE: &str = include_str!("probe.gd");
const PRESETS: &str = include_str!("export_presets.cfg");
/// How long the probe plays, in the game's own seconds.
const PLAY_SECONDS: &str = "6";
const IMPORT_TIME: Duration = Duration::from_secs(180);
const PLAY_TIME: Duration = Duration::from_secs(90);
const EXPORT_TIME: Duration = Duration::from_secs(300);
const OPEN_TIME: Duration = Duration::from_secs(12 * 3600);
/// A game that eats more memory than this while it is tried is stopped.
const MOST_MEMORY: &str = "--data=6442450944";
const MOST_PROBLEMS: usize = 12;
/// The pictures one try gives.
pub const MOMENTS: usize = 3;

/// What trying a game showed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    /// What the engine said is wrong, with file and line.
    pub problems: Vec<String>,
    /// Did anything change on the screen while its keys were pressed?
    pub moved: bool,
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Linux,
    Web,
}

impl Target {
    fn preset(self) -> &'static str {
        match self {
            Target::Linux => "Linux",
            Target::Web => "Web",
        }
    }

    /// The file that starts the game.
    pub fn file(self) -> &'static str {
        match self {
            Target::Linux => "game.x86_64",
            Target::Web => "index.html",
        }
    }

    fn template(self) -> &'static str {
        match self {
            Target::Linux => "linux_release.x86_64",
            Target::Web => "web_nothreads_release.zip",
        }
    }
}

/// How much of the project a program in the box may change.
#[derive(Clone, Copy, PartialEq)]
enum Hold {
    /// Its import cache only.
    Cache,
    /// Everything but the history.
    All,
}

pub struct Engine {
    program: PathBuf,
}

impl Engine {
    pub fn new(program: PathBuf) -> Self {
        Self { program }
    }

    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Why no game can be made or run here, if so.
    pub fn missing(&self) -> Option<String> {
        if !self.program.is_file() {
            return Some(format!("Godot is not at {}", self.program.display()));
        }
        ["bwrap", "xvfb-run", "git"].into_iter().find(|name| exec::which(name).is_none()).map(|name| format!("{name} is not installed"))
    }

    fn templates(&self) -> PathBuf {
        self.program.parent().unwrap_or(Path::new("/")).join("templates")
    }

    /// The box: the system's programs, Godot and the game, nothing else of this computer.
    fn boxed(&self, project: &Path, home: &Path, hold: Hold, screen: bool) -> Result<Vec<String>, String> {
        if let Some(problem) = self.missing() {
            return Err(problem);
        }
        let mut argv: Vec<String> = ["bwrap", "--unshare-all", "--die-with-parent", "--new-session", "--clearenv",
            "--ro-bind", "/usr", "/usr", "--ro-bind", "/etc", "/etc", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"].map(String::from).into();
        let mut add = |option: &str, from: &Path, to: &str| argv.extend([option.to_string(), from.display().to_string(), to.to_string()]);
        for name in ["/bin", "/sbin", "/lib", "/lib64"] {
            match std::fs::read_link(name) {
                Ok(target) => add("--symlink", &target, name),
                Err(_) if Path::new(name).is_dir() => add("--ro-bind", Path::new(name), name),
                Err(_) => {}
            }
        }
        std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
        add("--bind", home, "/home/player");
        add("--ro-bind", &self.program, "/godot/godot");
        if self.templates().is_dir() {
            add("--ro-bind", &self.templates(), "/godot/templates");
        }
        let inner = |name: &str| project.join(name);
        match hold {
            Hold::All => {
                add("--bind", project, "/game");
                // Git runs outside of the box and would do what is written there.
                if inner(".git").exists() {
                    add("--ro-bind", &inner(".git"), "/game/.git");
                }
            }
            Hold::Cache => {
                std::fs::create_dir_all(inner(".godot")).map_err(|e| e.to_string())?;
                add("--ro-bind", project, "/game");
                add("--bind", &inner(".godot"), "/game/.godot");
            }
        }
        let mut env: HashMap<&str, String> = HashMap::from([("PATH", "/usr/bin:/bin".into()), ("HOME", "/home/player".into()), ("LANG", "C.UTF-8".into())]);
        if screen {
            let own = exec::safe_env(&[]);
            let display = own.get("DISPLAY").filter(|d| !d.is_empty()).ok_or("there is no screen to show the game on")?;
            env.insert("DISPLAY", display.clone());
            add("--ro-bind", Path::new("/sys"), "/sys");
            add("--ro-bind-try", Path::new("/tmp/.X11-unix"), "/tmp/.X11-unix");
            add("--dev-bind-try", Path::new("/dev/dri"), "/dev/dri");
            let authority = own.get("XAUTHORITY").map(PathBuf::from).or_else(|| dirs::home_dir().map(|h| h.join(".Xauthority")));
            if let Some(file) = authority.filter(|f| f.is_file()) {
                add("--ro-bind", &file, "/tmp/.xauthority");
                env.insert("XAUTHORITY", "/tmp/.xauthority".into());
            }
            if let Some(runtime) = own.get("XDG_RUNTIME_DIR") {
                add("--ro-bind-try", &Path::new(runtime).join("pulse/native"), "/tmp/pulse");
                env.insert("PULSE_SERVER", "unix:/tmp/pulse".into());
            }
        } else {
            // Drawn by the processor: the graphics card stays free for the studio.
            env.insert("LIBGL_ALWAYS_SOFTWARE", "1".into());
        }
        for (name, value) in env {
            argv.extend(["--setenv".into(), name.into(), value]);
        }
        argv.extend(["--chdir".into(), "/game".into()]);
        Ok(argv)
    }

    /// Try a game: read all of it, then play it on a screen nobody sees. The pictures go
    /// to `pictures` as 0.png, 1.png…
    pub async fn check(&self, project: &Path, pictures: &Path) -> Result<Report, String> {
        let place = tempfile::tempdir().map_err(|e| e.to_string())?;
        let (home, out, probe) = (place.path().join("home"), place.path().join("out"), place.path().join("probe.gd"));
        std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        std::fs::write(&probe, PROBE).map_err(|e| e.to_string())?;

        let mut import = self.boxed(project, &home, Hold::All, false)?;
        import.extend(["/godot/godot", "--headless", "--import"].map(String::from));
        let read = run(&import, IMPORT_TIME).await;
        if read.code == 124 {
            return Err("Godot did not finish reading the project".into());
        }

        let mut play = self.boxed(project, &home, Hold::Cache, false)?;
        for (option, from, to) in [("--bind", &out, "/out"), ("--ro-bind", &probe, "/probe.gd")] {
            play.extend([option.to_string(), from.display().to_string(), to.to_string()]);
        }
        play.extend(["prlimit", MOST_MEMORY, "xvfb-run", "-a", "-s", "-screen 0 1280x720x24", "/godot/godot", "--rendering-driver", "opengl3",
            "--audio-driver", "Dummy", "--fixed-fps", "30", "--script", "/probe.gd", "--", "/out", PLAY_SECONDS].map(String::from));
        let played = run(&play, PLAY_TIME).await;

        let mut report = told(&played.stdout);
        report.problems = problems(&format!("{}\n{}", read.stderr, played.stderr));
        if played.code == 124 {
            report.problems.insert(0, "The game froze: it stopped answering. Look for a loop that never ends.".into());
        } else if report.problems.is_empty() && !played.stdout.contains(TOLD) {
            report.problems.push(format!("The game closed by itself or crashed (exit {}): {}", played.code, last_lines(&played.stderr)));
        }
        std::fs::create_dir_all(pictures).map_err(|e| e.to_string())?;
        for moment in 0..MOMENTS {
            let name = format!("{moment}.png");
            // A picture of an earlier try says nothing of this one.
            let _ = std::fs::remove_file(pictures.join(&name));
            let _ = std::fs::copy(out.join(&name), pictures.join(&name));
        }
        Ok(report)
    }

    /// Let the user play, or work on the game in Godot's editor. Ends when the window is
    /// closed, with what went wrong in the game meanwhile.
    pub async fn show(&self, project: &Path, home: &Path, editor: bool) -> Result<Vec<String>, String> {
        let mut argv = self.boxed(project, home, if editor { Hold::All } else { Hold::Cache }, true)?;
        argv.push("/godot/godot".into());
        argv.extend(editor.then(|| "--editor".to_string()));
        let ran = run(&argv, OPEN_TIME).await;
        let problems = problems(&ran.stderr);
        if ran.code != 0 && problems.is_empty() && !editor {
            return Err(format!("the game closed with an error (exit {}): {}", ran.code, last_lines(&ran.stderr)));
        }
        Ok(problems)
    }

    /// Make a program or a web page of the game in `to`.
    pub async fn export(&self, project: &Path, target: Target, to: &Path) -> Result<PathBuf, String> {
        let template = self.templates().join(target.template());
        if !template.is_file() {
            return Err(format!("the export template is not at {}", template.display()));
        }
        // From a copy: the settings of the export name places in the box.
        let place = tempfile::tempdir().map_err(|e| e.to_string())?;
        let (copy, home, out) = (place.path().join("game"), place.path().join("home"), place.path().join("out"));
        copy_tree(project, &copy).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        std::fs::write(copy.join("export_presets.cfg"), PRESETS).map_err(|e| e.to_string())?;
        let mut argv = self.boxed(&copy, &home, Hold::All, false)?;
        argv.extend(["--bind".into(), out.display().to_string(), "/out".into()]);
        argv.extend(["/godot/godot", "--headless", "--export-release", target.preset()].map(String::from));
        argv.push(format!("/out/{}", target.file()));
        let ran = run(&argv, EXPORT_TIME).await;
        if !out.join(target.file()).is_file() {
            return Err(format!("Godot could not export the game: {}", last_lines(&ran.stderr)));
        }
        if to.exists() {
            std::fs::remove_dir_all(to).map_err(|e| e.to_string())?;
        }
        copy_tree(&out, to).map_err(|e| e.to_string())?;
        Ok(to.join(target.file()))
    }
}

async fn run(argv: &[String], time: Duration) -> exec::Output {
    let mut ran = exec::run(argv, time, None, None, None).await;
    ran.stderr = plain(&ran.stderr);
    ran
}

/// Files and folders, no links and not Godot's cache nor the history.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (kind, name) = (entry.file_type()?, entry.file_name());
        if kind.is_dir() && name != ".git" && name != ".godot" {
            copy_tree(&entry.path(), &to.join(name))?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), to.join(name))?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- what Godot says

/// The probe's line begins with this.
const TOLD: &str = "JARVIS ";

fn told(said: &str) -> Report {
    let about: Value = said.lines().find_map(|line| line.strip_prefix(TOLD)).and_then(|json| serde_json::from_str(json).ok()).unwrap_or_default();
    Report {
        moved: about["moved"].as_bool().unwrap_or(false),
        keys: about["keys"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect(),
        ..Default::default()
    }
}

fn plain(text: &str) -> String {
    static COLORS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-9;]*m").unwrap());
    COLORS.replace_all(text, "").into_owned()
}

fn last_lines(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join(" | ")
}

/// The faults in the game's own files, each once. What Godot says of the computer (no
/// vertical sync, say) or of itself at the end is none.
pub fn problems(said: &str) -> Vec<String> {
    static PLACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\((res://[^)\s]+)\)").unwrap());
    let lines: Vec<&str> = said.lines().collect();
    let mut found: Vec<String> = vec![];
    for (i, line) in lines.iter().enumerate() {
        let Some((kind, message)) = ["SCRIPT ERROR: ", "USER ERROR: ", "ERROR: "].into_iter().find_map(|k| line.strip_prefix(k).map(|m| (k, m.trim()))) else { continue };
        // Its place is in one of the indented lines that follow.
        let place = lines[i + 1..].iter().take_while(|l| l.starts_with([' ', '\t'])).find_map(|l| PLACE.captures(l)).map(|c| c[1].to_string());
        if place.is_none() && kind == "ERROR: " && !message.contains("res://") {
            continue;
        }
        let problem = place.map_or_else(|| message.to_string(), |place| format!("{place}: {message}"));
        if !found.contains(&problem) {
            found.push(problem);
        }
    }
    found.truncate(MOST_PROBLEMS);
    found
}
