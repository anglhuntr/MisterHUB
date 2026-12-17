//! Start at sign-in: a launch agent (`~/Library/LaunchAgents`) on macOS, an autostart entry
//! (`~/.config/autostart`) on Linux. Both keep the command as a list of arguments; here it is
//! the same command line Windows keeps, with each argument in double quotes.

use std::path::PathBuf;

use anyhow::Context;

/// The launch agent's name, which macOS shows in Login Items.
const LABEL: &str = "io.github.anglhuntr.misterhub";

#[cfg(target_os = "macos")]
fn file() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some(
        home.join("Library/LaunchAgents")
            .join(format!("{LABEL}.plist")),
    )
}

#[cfg(not(target_os = "macos"))]
fn file() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|d| !d.is_empty())
        .map_or_else(|| home.join(".config"), PathBuf::from);
    Some(config.join("autostart").join("misterhub.desktop"))
}

/// The command line registered to start at sign-in, if any.
pub fn registered() -> Option<String> {
    let text = std::fs::read_to_string(file()?).ok()?;
    let args = if cfg!(target_os = "macos") {
        plist_args(&text)
    } else {
        text.lines()
            .find_map(|l| l.strip_prefix("Exec="))
            .map(split)?
    };
    (!args.is_empty()).then(|| join(&args))
}

/// Register `command` to run at sign-in, or remove the registration.
pub fn set(command: Option<&str>) -> anyhow::Result<()> {
    let path = file().context("$HOME is not set")?;
    let Some(command) = command else {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    };
    let args = split(command);
    let text = if cfg!(target_os = "macos") {
        plist(&args)
    } else {
        desktop_entry(&args)
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))
}

/// The command line this process would register: its own executable started with
/// `--background` (so Settings doesn't open at every sign-in), plus `--config` when the config
/// is not in the default place.
pub fn command_for(config: Option<&std::path::Path>) -> anyhow::Result<String> {
    let exe = std::env::current_exe()?;
    let mut cmd = format!("\"{}\" --background", exe.display());
    if let Some(c) = config {
        cmd.push_str(&format!(" --config \"{}\"", c.display()));
    }
    Ok(cmd)
}

/// Only Windows had the old `modhub` entry.
pub fn migrate_legacy(_command: &str) -> anyhow::Result<bool> {
    Ok(false)
}

/// Only Windows had the program under its old name.
pub fn follow_rename(_command: &str) -> anyhow::Result<bool> {
    Ok(false)
}

/// Entries made before `--background` start MisterHUB as if by hand, which now opens Settings.
/// If the entry starts this program without it, register `command` instead. Returns whether it
/// did.
pub fn add_background(command: &str) -> anyhow::Result<bool> {
    let Some(old) = registered() else {
        return Ok(false);
    };
    let old = split(&old);
    if old.first() != split(command).first() || old.iter().any(|a| a == "--background") {
        return Ok(false);
    }
    set(Some(command))?;
    Ok(true)
}

/// The arguments of a command line: double-quoted parts kept whole, the rest split at spaces.
fn split(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in command.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            ' ' if !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

fn join(args: &[String]) -> String {
    args.iter()
        .map(|a| format!("\"{a}\""))
        .collect::<Vec<_>>()
        .join(" ")
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// A launch agent that runs `args` at sign-in.
fn plist(args: &[String]) -> String {
    let list: String = args
        .iter()
        .map(|a| format!("        <string>{}</string>\n", xml_escape(a)))
        .collect();
    let label = LABEL;
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
{list}    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>ProcessType</key>
    <string>Interactive</string>
</dict>
</plist>
"#
    )
}

/// The arguments in a launch agent [`plist`] wrote.
fn plist_args(text: &str) -> Vec<String> {
    let Some(start) = text.find("<key>ProgramArguments</key>") else {
        return Vec::new();
    };
    let rest = &text[start..];
    let end = rest.find("</array>").unwrap_or(rest.len());
    rest[..end]
        .split("<string>")
        .skip(1)
        .filter_map(|s| s.split_once("</string>"))
        .map(|(a, _)| xml_unescape(a))
        .collect()
}

/// An autostart entry that runs `args` at sign-in. Exec takes double-quoted arguments, with `"`,
/// `` ` ``, `$` and `\` escaped by a backslash inside them.
fn desktop_entry(args: &[String]) -> String {
    let exec: Vec<String> = args
        .iter()
        .map(|a| {
            let mut q = String::from('"');
            for c in a.chars() {
                if matches!(c, '"' | '`' | '$' | '\\') {
                    q.push('\\');
                }
                q.push(c);
            }
            q.push('"');
            // Then as the file's own strings are read: a backslash doubled, and `%` (Exec's
            // field codes) doubled too.
            q.replace('\\', "\\\\").replace('%', "%%")
        })
        .collect();
    format!(
        "[Desktop Entry]\nType=Application\nName=MisterHUB\nExec={}\nX-GNOME-Autostart-enabled=true\nNoDisplay=true\n",
        exec.join(" ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_survive_both_formats() {
        let cmd = r#""/Applications/MisterHUB.app/Contents/MacOS/MisterHUB" --config "/Users/a b/c&d.toml""#;
        let args = split(cmd);
        assert_eq!(
            args,
            [
                "/Applications/MisterHUB.app/Contents/MacOS/MisterHUB",
                "--config",
                "/Users/a b/c&d.toml"
            ]
        );
        assert_eq!(plist_args(&plist(&args)), args);
        assert_eq!(
            join(&args),
            r#""/Applications/MisterHUB.app/Contents/MacOS/MisterHUB" "--config" "/Users/a b/c&d.toml""#
        );
        assert!(desktop_entry(&args).contains(r#"Exec="/Applications/MisterHUB.app/Contents/MacOS/MisterHUB" "--config" "/Users/a b/c&d.toml""#));
    }
}
