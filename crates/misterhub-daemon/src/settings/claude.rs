//! Connecting Claude Code: entries in its own settings (`~/.claude/settings.json`) that make it
//! run `MisterHUB --claude-hook` when something happens in a session (see [`crate::claude`]).
//!
//! Added only when asked for in Settings, which shows them first. Everything else in the file
//! stays as it is and in its order, the file is copied to `settings.json.before-misterhub`
//! before the first change, and one that can't be read as JSON is left alone.

use std::path::{Path, PathBuf};

use anyhow::Context;
use serde_json::{Map, Value as Json, json};

use crate::claude::FLAG;
use crate::log;

/// What Claude Code tells of. Only a question for permission waits for MisterHUB (and shows its
/// own question meanwhile); the rest goes on without waiting.
const EVENTS: [&str; 10] = [
    "SessionStart",
    "UserPromptSubmit",
    "PermissionRequest",
    "PostToolUse",
    "PostToolUseFailure",
    "Notification",
    "Stop",
    "StopFailure",
    "Interrupt",
    "SessionEnd",
];

/// Claude Code's own settings: in `CLAUDE_CONFIG_DIR`, or `.claude` in the home folder.
fn file() -> anyhow::Result<PathBuf> {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            Some(PathBuf::from(std::env::var_os(home)?).join(".claude"))
        })
        .context("there's no home folder to find Claude Code's settings in")?;
    Ok(dir.join("settings.json"))
}

/// The settings in `file`: none there is an empty one.
fn read(file: &Path) -> anyhow::Result<Map<String, Json>> {
    let text = match std::fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_str(text) {
        Ok(Json::Object(m)) => Ok(m),
        Ok(_) => anyhow::bail!("{} isn't a settings file", file.display()),
        Err(e) => anyhow::bail!(
            "{} has a mistake in it, so it was left alone: {e}",
            file.display()
        ),
    }
}

fn write(file: &Path, settings: &Map<String, Json>) -> anyhow::Result<()> {
    // Through a link to where the file really is, so it stays a link.
    let real = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    if let Some(dir) = real.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let kept = file.with_file_name("settings.json.before-misterhub");
    if real.exists() && !kept.exists() {
        std::fs::copy(&real, &kept).with_context(|| format!("writing {}", kept.display()))?;
    }
    // As Claude Code writes it.
    let text = serde_json::to_string_pretty(settings)? + "\n";
    super::write_atomically(&real, &text)
}

/// The hook that runs `exe` for `event`, with the config at `config` when it isn't the usual one.
fn entry(event: &str, exe: &str, config: Option<&Path>) -> Json {
    let mut args = vec![json!(FLAG)];
    if let Some(c) = config {
        args.extend([json!("--config"), json!(c.display().to_string())]);
    }
    let mut hook = json!({ "type": "command", "command": exe, "args": args });
    match event {
        "PermissionRequest" => hook["timeout"] = json!(600),
        // As it ends there's no time for one that isn't waited for.
        "SessionEnd" => hook["timeout"] = json!(5),
        _ => {
            hook["async"] = json!(true);
            hook["timeout"] = json!(30);
        }
    }
    json!({ "hooks": [hook] })
}

/// Whether `hook` is one of ours, whichever copy of MisterHUB it runs.
fn ours(hook: &Json) -> bool {
    hook["args"][0] == FLAG
}

/// Take out our hooks that `which` picks, and what's empty without them.
fn take_out(settings: &mut Map<String, Json>, which: impl Fn(&Json) -> bool) -> bool {
    let Some(hooks) = settings.get_mut("hooks").and_then(Json::as_object_mut) else {
        return false;
    };
    let mut any = false;
    hooks.retain(|_, groups| {
        let Some(list) = groups.as_array_mut() else {
            return true;
        };
        let mut touched = false;
        list.retain_mut(|g| {
            let Some(inner) = g.get_mut("hooks").and_then(Json::as_array_mut) else {
                return true;
            };
            let before = inner.len();
            inner.retain(|h| !(ours(h) && which(h)));
            let took = inner.len() != before;
            touched |= took;
            !(took && inner.is_empty())
        });
        any |= touched;
        !(touched && list.is_empty())
    });
    if any && hooks.is_empty() {
        settings.remove("hooks");
    }
    any
}

fn put_in(
    settings: &mut Map<String, Json>,
    exe: &str,
    config: Option<&Path>,
) -> anyhow::Result<()> {
    take_out(settings, |_| true);
    let hooks = settings.entry("hooks").or_insert_with(|| json!({}));
    let odd = "Claude Code's settings have hooks in a form MisterHUB doesn't know";
    let hooks = hooks.as_object_mut().context(odd)?;
    for event in EVENTS {
        let groups = hooks.entry(event).or_insert_with(|| json!([]));
        let groups = groups.as_array_mut().context(odd)?;
        groups.push(entry(event, exe, config));
    }
    Ok(())
}

/// Whether every one of our hooks is there and runs `exe` with `config`; `None` with none there.
fn is_in(settings: &Map<String, Json>, exe: &str, config: Option<&Path>) -> Option<bool> {
    let mut some = false;
    let mut all = true;
    for event in EVENTS {
        let wanted = &entry(event, exe, config)["hooks"][0];
        let groups = settings.get("hooks").map(|h| &h[event]);
        let mut found = groups
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(|g| g["hooks"].as_array())
            .flatten()
            .filter(|h| ours(h))
            .peekable();
        some |= found.peek().is_some();
        all &= found.any(|h| h == wanted);
    }
    some.then_some(all)
}

/// This program, as Claude Code is to run it.
fn program() -> anyhow::Result<String> {
    // In an AppImage the program itself is somewhere new each time.
    let exe = match std::env::var_os("APPIMAGE") {
        Some(p) if cfg!(target_os = "linux") => PathBuf::from(p),
        _ => std::env::current_exe()?,
    };
    Ok(exe.display().to_string())
}

/// The config, when it's not where a hook finds it by itself.
fn unusual(config: &Path) -> Option<&Path> {
    (crate::config::Config::default_path().as_deref() != Some(config)).then_some(config)
}

/// For Settings: where Claude Code's settings are, whether it's connected (`null`: it isn't;
/// `false`: to another copy of MisterHUB, or an older one), and what connecting adds.
pub fn status(config: &Path) -> anyhow::Result<Json> {
    let file = file()?;
    let config = unusual(config);
    let exe = program()?;
    let settings = read(&file);
    let found = file.parent().is_some_and(Path::is_dir);
    let mut adds = Map::new();
    put_in(&mut adds, &exe, config)?;
    let (connected, off, problem) = match &settings {
        Ok(s) => (
            is_in(s, &exe, config),
            s.get("disableAllHooks") == Some(&json!(true)),
            None,
        ),
        Err(e) => (None, false, Some(format!("{e:#}"))),
    };
    Ok(json!({
        "file": file.display().to_string(),
        "found": found,
        "connected": connected,
        "off": off,
        "problem": problem,
        "adds": serde_json::to_string_pretty(&adds)?,
    }))
}

pub fn connect(config: &Path) -> anyhow::Result<Json> {
    let file = file()?;
    let mut settings = read(&file)?;
    put_in(&mut settings, &program()?, unusual(config))?;
    write(&file, &settings)?;
    log!("settings: connected Claude Code, in {}", file.display());
    status(config)
}

pub fn disconnect(config: &Path) -> anyhow::Result<Json> {
    leave(|_| true)?;
    status(config)
}

/// Before this copy of MisterHUB is removed: take out the hooks that run it.
pub fn forget_this_copy() -> anyhow::Result<()> {
    let exe = program()?;
    leave(|h| {
        h["command"]
            .as_str()
            .is_some_and(|c| c.eq_ignore_ascii_case(&exe))
    })
}

fn leave(which: impl Fn(&Json) -> bool) -> anyhow::Result<()> {
    let file = file()?;
    let mut settings = read(&file)?;
    if take_out(&mut settings, which) {
        write(&file, &settings)?;
        log!("settings: disconnected Claude Code, in {}", file.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Program Files\MisterHUB\MisterHUB.exe";

    fn object(text: &str) -> Map<String, Json> {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn connecting_adds_and_takes_away_only_our_hooks() {
        let theirs = r#"{"zeta":1,"model":"opus","hooks":{"Stop":[{"matcher":"x","hooks":[{"type":"command","command":"say done"}]}],"PreToolUse":[]},"alpha":[2,1]}"#;
        let mut s = object(theirs);
        assert_eq!(is_in(&s, EXE, None), None);
        put_in(&mut s, EXE, None).unwrap();
        assert_eq!(is_in(&s, EXE, None), Some(true));
        // Another copy, or another config.
        assert_eq!(is_in(&s, "D:\\MisterHUB.exe", None), Some(false));
        assert_eq!(is_in(&s, EXE, Some(Path::new("x.toml"))), Some(false));
        assert_eq!(s["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(s["hooks"]["Stop"][0]["hooks"][0]["command"], "say done");
        // Only the question waits; the rest mustn't hold Claude up.
        for event in EVENTS {
            let hook = &s["hooks"][event].as_array().unwrap().last().unwrap()["hooks"][0];
            let waited_for = matches!(event, "PermissionRequest" | "SessionEnd");
            assert_eq!(hook["async"] == true, !waited_for, "{event}");
        }
        // Twice is as once.
        let once = s.clone();
        put_in(&mut s, EXE, None).unwrap();
        assert_eq!(s, once);
        assert!(take_out(&mut s, |_| true));
        // In the order it was in, too.
        assert_eq!(serde_json::to_string(&s).unwrap(), theirs);
        assert!(!take_out(&mut s, |_| true));

        let mut empty = Map::new();
        put_in(&mut empty, EXE, None).unwrap();
        assert!(!take_out(&mut empty, |h| h["command"] != EXE));
        assert!(take_out(&mut empty, |h| h["command"] == EXE));
        assert!(empty.is_empty());
        assert!(put_in(&mut object(r#"{"hooks":[]}"#), EXE, None).is_err());
        assert!(put_in(&mut object(r#"{"hooks":{"Stop":{}}}"#), EXE, None).is_err());
    }

    #[test]
    fn the_file_is_kept_before_its_changed_and_left_alone_when_it_has_mistakes() {
        let dir = std::env::temp_dir().join(format!("misterhub-cc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        assert!(read(&file).unwrap().is_empty());
        std::fs::write(&file, "\u{feff}{ \"model\": \"opus\" }").unwrap();
        let mut s = read(&file).unwrap();
        put_in(&mut s, EXE, None).unwrap();
        write(&file, &s).unwrap();
        write(&file, &Map::new()).unwrap();
        let kept = std::fs::read_to_string(dir.join("settings.json.before-misterhub")).unwrap();
        assert!(kept.contains("opus") && !kept.contains(FLAG));
        for bad in ["{ \"model\": ", "[1]", "// mine\n{}"] {
            std::fs::write(&file, bad).unwrap();
            assert!(read(&file).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
