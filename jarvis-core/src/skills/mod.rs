//! Your own skills: teach Jarvis a program, a web hook, or a way of doing something.
//!
//! Each skill is a folder `<data>/skills/<name>/` with a `SKILL.md`: YAML front matter that
//! says what the skill is, then free text with instructions for Jarvis. Three kinds:
//!
//! ```text
//! instructions  Text only. Jarvis reads it when the task matches (Claude-style skills
//!               with just `name` and `description` load as this kind).
//! command       Runs one program with arguments, never through a shell:
//!               command: [ffmpeg, -i, "{input}", "{output}"]
//! http          Calls a web address (n8n, Home Assistant, a webhook, any API):
//!               request: {method: POST, url: ..., headers: ..., json: ...}
//! ```
//!
//! `{name}` in a command or request is filled from the call's arguments (declared under
//! `params`); `${VAR}` in `env`, `url`, `headers` and `json` is read from the environment
//! (`.env`) at call time, so keys never sit in the skill file. `{dir}` is the skill's own
//! folder, for scripts that come with it.
//!
//! Every call goes through the permission manager with the skill's `risk` (default
//! `write`: Jarvis asks first in the balanced mode).

pub mod call;
pub mod def;
pub mod github;
pub mod learn;
pub mod store;
pub mod tools;
