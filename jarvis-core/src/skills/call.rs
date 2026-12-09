//! Calling a skill: its arguments checked and typed, then the program run (never through
//! a shell) or the web request sent.

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Map, Value};

use super::def::{fill_placeholders, placeholders, value_text, SkillDef, ENV_REF};
use crate::tools::exec;

const MAX_OUTPUT: usize = 12_000;

/// Reads `${NAME}` (the real environment, or a test's).
pub type EnvLookup<'a> = &'a dyn Fn(&str) -> Option<String>;

pub fn real_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// `text` with every `${NAME}` read from the environment; else the first name not set.
pub fn fill_env(text: &str, env: EnvLookup) -> Result<String, String> {
    let mut missing = None;
    let out = ENV_REF.replace_all(text, |c: &regex::Captures| {
        env(&c[1]).unwrap_or_else(|| {
            missing.get_or_insert_with(|| c[1].to_string());
            String::new()
        })
    });
    missing.map_or_else(|| Ok(out.into_owned()), Err)
}

/// `text` with every `${NAME}` read from the environment.
pub fn expand_env(text: &str, env: EnvLookup) -> Result<String, String> {
    fill_env(text, env).map_err(|name| format!("${{{name}}} is not set — add {name}=… to .env and restart Jarvis"))
}

/// The declared arguments with their types; an empty optional one is left out.
fn typed(skill: &SkillDef, arguments: &Value) -> Result<Map<String, Value>, String> {
    let mut values = Map::new();
    for (name, param) in &skill.params {
        let value = arguments.get(name).filter(|v| !v.is_null()).unwrap_or(&param.default);
        if value.is_null() || value == "" {
            if param.required {
                return Err(format!("{name} is required"));
            }
            continue;
        }
        let wrong = || format!("{name} must be a {}", param.kind);
        let value = match param.kind.as_str() {
            "integer" => match value {
                Value::Number(n) => json!(n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)).ok_or_else(wrong)?),
                Value::Bool(b) => json!(i64::from(*b)),
                Value::String(s) => json!(s.trim().parse::<i64>().map_err(|_| wrong())?),
                _ => return Err(wrong()),
            },
            "number" => match value {
                Value::Number(n) => json!(n.as_f64().ok_or_else(wrong)?),
                Value::Bool(b) => json!(f64::from(u8::from(*b))),
                Value::String(s) => json!(s.trim().parse::<f64>().map_err(|_| wrong())?),
                _ => return Err(wrong()),
            },
            "boolean" => match value {
                Value::Bool(b) => json!(b),
                other => json!(["1", "true", "yes"].contains(&value_text(other).to_lowercase().as_str())),
            },
            _ => json!(value_text(value)),
        };
        if let Some(choices) = &param.choices {
            if !choices.contains(&value) {
                let shown: Vec<String> = choices.iter().map(Value::to_string).collect();
                return Err(format!("{name} must be one of [{}]", shown.join(", ")));
            }
        }
        if value.as_str().is_some_and(|s| s.contains('\0')) {
            return Err(format!("{name} contains a NUL character"));
        }
        values.insert(name.clone(), value);
    }
    Ok(values)
}

/// The program and its arguments, placeholders filled; an empty optional drops its argument.
pub fn build_argv(skill: &SkillDef, arguments: &Value, folder: &Path) -> Result<Vec<String>, String> {
    let mut values = typed(skill, arguments)?;
    values.insert("dir".into(), json!(folder.to_string_lossy()));
    let mut argv = vec![];
    for (index, part) in skill.command.iter().enumerate() {
        let names: Vec<String> = placeholders(part).into_iter().map(|(_, _, n)| n).collect();
        if names.iter().any(|n| !values.contains_key(n)) {
            continue; // an optional argument that was not given
        }
        for name in &names {
            let dash_ok = name == "dir" || skill.params.get(name).is_some_and(|p| p.allow_dash);
            if index > 0 && value_text(&values[name]).starts_with('-') && !dash_ok {
                return Err(format!("{name} may not start with '-' (it would read as an option)"));
            }
        }
        let filled = fill_placeholders(part, |n| value_text(&values[n]));
        argv.push(if index == 0 { crate::tools::paths::expand(&filled).to_string_lossy().into_owned() } else { filled });
    }
    Ok(argv)
}

/// Everything but letters, digits and `_.-~` percent-encoded (Python's `quote(…, safe="")`).
fn quote_all(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"_.-~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn fill_json(value: &Value, values: &Map<String, Value>, env: EnvLookup) -> Result<Value, String> {
    Ok(match value {
        Value::String(text) => {
            if let [(0, end, name)] = placeholders(text).as_slice() {
                if *end == text.len() && values.contains_key(name) {
                    return Ok(values[name].clone()); // keeps the type: numbers stay numbers
                }
            }
            let filled = fill_placeholders(text, |n| values.get(n).map(value_text).unwrap_or_default());
            json!(expand_env(&filled, env)?)
        }
        Value::Array(items) => Value::Array(items.iter().map(|v| fill_json(v, values, env)).collect::<Result<_, _>>()?),
        Value::Object(map) => {
            Value::Object(map.iter().map(|(k, v)| fill_json(v, values, env).map(|v| (k.clone(), v))).collect::<Result<_, _>>()?)
        }
        other => other.clone(),
    })
}

/// The request to send: method, url, headers, params (the query) and json.
pub fn build_request(skill: &SkillDef, arguments: &Value, env: EnvLookup) -> Result<Value, String> {
    let request = skill.request.as_ref().ok_or("not an http skill")?;
    let values = typed(skill, arguments)?;
    let url = fill_placeholders(&request.url, |n| quote_all(&values.get(n).map(value_text).unwrap_or_default()));
    let url = expand_env(&url, env)?;
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("url must start with http:// or https://".into());
    }
    let each = |map: &std::collections::BTreeMap<String, String>| -> Result<Map<String, Value>, String> {
        map.iter().map(|(k, v)| fill_json(&json!(v), &values, env).map(|v| (k.clone(), v))).collect()
    };
    let mut out = json!({"method": request.method, "url": url, "headers": each(&request.headers)?, "params": each(&request.query)?});
    if !request.body.is_null() && request.method != "GET" {
        out["json"] = fill_json(&request.body, &values, env)?;
    }
    Ok(out)
}

fn clip(text: &str) -> String {
    if text.chars().count() <= MAX_OUTPUT {
        return text.to_string();
    }
    format!("{}\n… [output cut]", text.chars().take(MAX_OUTPUT).collect::<String>())
}

/// Run a skill with the model's arguments; the error is what the model reads.
pub async fn run_skill(skill: &SkillDef, folder: &Path, arguments: &Value) -> Result<String, String> {
    match skill.kind.as_str() {
        "instructions" => {
            let text = skill.instructions.replace("{dir}", &folder.to_string_lossy());
            Ok(if text.is_empty() { skill.description.clone() } else { text })
        }
        "command" => {
            let argv = build_argv(skill, arguments, folder)?;
            if exec::which(&argv[0]).is_none() {
                return Err(format!("program not found: {}", argv[0]));
            }
            let extra: Vec<(&str, String)> =
                skill.env.iter().map(|(k, v)| expand_env(v, &real_env).map(|v| (k.as_str(), v))).collect::<Result<_, _>>()?;
            let cwd = if skill.cwd.is_empty() { folder.to_path_buf() } else { crate::tools::paths::expand(&expand_env(&skill.cwd, &real_env)?) };
            let limit = Duration::from_secs_f64(skill.timeout);
            let out = exec::run(&argv, limit, Some(&cwd), None, Some(exec::safe_env(&extra))).await;
            let mut parts = vec![format!("exit code {}", out.code)];
            if !out.stdout.trim().is_empty() {
                parts.push(out.stdout.trim().to_string());
            }
            if !out.stderr.trim().is_empty() {
                parts.push(format!("stderr:\n{}", out.stderr.trim()));
            }
            Ok(clip(&parts.join("\n")))
        }
        _ => {
            let request = build_request(skill, arguments, &real_env)?;
            let client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs_f64(skill.timeout))
                .build()
                .map_err(|e| e.to_string())?;
            let method = reqwest::Method::from_bytes(request["method"].as_str().unwrap_or("POST").as_bytes()).map_err(|e| e.to_string())?;
            let mut call = client.request(method, request["url"].as_str().unwrap_or(""));
            for (key, value) in request["headers"].as_object().into_iter().flatten() {
                call = call.header(key, value_text(value));
            }
            let query: Vec<(String, String)> =
                request["params"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), value_text(v))).collect();
            call = call.query(&query);
            if let Some(body) = request.get("json") {
                call = call.json(body);
            }
            let response = call.send().await.map_err(|e| {
                let kind = if e.is_timeout() { "TimeoutException" } else if e.is_connect() { "ConnectError" } else { "RequestError" };
                format!("request failed: {kind}")
            })?;
            let status = response.status().as_u16();
            let body = response.text().await.unwrap_or_default();
            Ok(clip(format!("HTTP {status}\n{body}").trim()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::def::parse_skill;

    fn fixture() -> (Value, Value) {
        let cases = serde_json::from_str(include_str!("../../tests/data/skills_cases.json")).unwrap();
        let sources = serde_json::from_str(include_str!("../../tests/data/skills_sources.json")).unwrap();
        (cases, sources)
    }

    #[test]
    fn commands_are_built_like_jarvis() {
        let (cases, sources) = fixture();
        for case in cases["argv"].as_array().unwrap() {
            let skill = parse_skill(sources[case["skill"].as_str().unwrap()].as_str().unwrap()).unwrap();
            match build_argv(&skill, &case["args"], Path::new("/skills/x")) {
                Ok(argv) => assert_eq!(json!(argv), case["argv"], "{case}"),
                Err(e) => assert_eq!(json!(e), case["error"], "{case}"),
            }
        }
    }

    #[test]
    fn requests_are_built_like_jarvis() {
        let (cases, sources) = fixture();
        let skill = parse_skill(sources["http"].as_str().unwrap()).unwrap();
        // The fixture was made with these two in the environment.
        let env = |name: &str| match name {
            "FX_HOST" => Some("https://hooks.example.com".to_string()),
            "FX_TOKEN" => Some("tok-123456789".to_string()),
            _ => None,
        };
        for case in cases["request"].as_array().unwrap() {
            match build_request(&skill, &case["args"], &env) {
                Ok(request) => assert_eq!(request, case["request"], "{case}"),
                Err(e) => assert_eq!(json!(e), case["error"], "{case}"),
            }
        }
        let missing = build_request(&skill, &json!({"path": "p"}), &|_| None).unwrap_err();
        assert!(missing.starts_with("${FX_HOST} is not set"), "{missing}");
    }
}
