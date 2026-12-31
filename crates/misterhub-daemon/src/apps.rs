//! An app a key names, and which open windows are its: for closing an app, and for the mark on
//! a key whose app is open.

use crate::config::AppRule;
use crate::foreground::Window;
use crate::installed::{self, App};

/// The app `name` means: a program (`"spotify"`), a window of one (`"chrome: YouTube"`), or an
/// installed app by its name (`"Apple Music"`), which finds Store apps too.
#[derive(Debug, Clone)]
pub struct Named {
    rule: Option<AppRule>,
    app: Option<App>,
}

/// Look `name` up among the apps known so far: never waits for Windows to list them.
pub fn named(name: &str) -> Named {
    find(name, &installed::known())
}

fn find(name: &str, apps: &[App]) -> Named {
    Named {
        rule: AppRule::parse(name).ok(),
        app: installed::find(apps, name).cloned(),
    }
}

/// Whether `name` can name an app in a config: anything but nothing, or a program's path.
pub fn check(name: &str) -> Result<(), String> {
    let n = name.trim();
    let b = n.as_bytes();
    if n.is_empty() {
        return Err("name the app, such as \"spotify\"".into());
    }
    if n.starts_with(['\\', '/']) || (b.len() > 2 && b[1] == b':' && matches!(b[2], b'\\' | b'/')) {
        return Err(format!("app {name:?}: give the app's name, not its path"));
    }
    Ok(())
}

impl Named {
    /// Whether `program`, as a config runs it, is this app itself rather than what starts it.
    pub fn is(&self, program: &str) -> bool {
        let exe = program.rsplit(['/', '\\']).next().unwrap_or(program);
        let w = Window {
            exe: exe.to_owned(),
            title: String::new(),
            class: String::new(),
            pid: 0,
        };
        self.owns(&w, |_| None)
    }

    /// Whether `w` is a window of this app. `id` gives the Start menu id of a window's program,
    /// asked for only when nothing else tells.
    pub fn owns(&self, w: &Window, id: impl FnOnce(&Window) -> Option<String>) -> bool {
        if self
            .rule
            .as_ref()
            .is_some_and(|r| r.matches(&w.exe, &w.title))
        {
            return true;
        }
        let Some(app) = &self.app else { return false };
        if let Some(p) = &app.program {
            return crate::foreground::program(&w.exe) == crate::foreground::program(p);
        }
        // A Store app's window belongs to a frame, which is all there is while it's minimized.
        if w.exe.eq_ignore_ascii_case("ApplicationFrameHost.exe") {
            return w.title == app.name;
        }
        // Store apps' ids have a "!" in them; others are of no use here.
        app.id.contains('!') && id(w).is_some_and(|i| i.eq_ignore_ascii_case(&app.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, id: &str, program: Option<&str>) -> App {
        App {
            name: name.into(),
            id: id.into(),
            program: program.map(str::to_owned),
        }
    }

    fn window(exe: &str, title: &str) -> Window {
        Window {
            exe: exe.into(),
            title: title.into(),
            ..Window::default()
        }
    }

    #[test]
    fn an_apps_windows_are_found_by_program_name_or_id() {
        let apps = [
            app("Spotify", "Spotify.Exe", Some("Spotify")),
            app(
                "Visual Studio Code",
                "Microsoft.VisualStudioCode",
                Some("Code"),
            ),
            app("Apple Music", "AppleInc.AppleMusicWin_nz!App", None),
        ];
        let none = |_: &Window| None;
        let owns = |name: &str, w: &Window| find(name, &apps).owns(w, none);
        assert!(owns("spotify", &window("Spotify.exe", "a song")));
        assert!(!owns("spotify", &window("chrome.exe", "Spotify")));
        // By the name the Start menu shows, when the program is called something else.
        assert!(owns("Visual Studio Code", &window("Code.exe", "x.rs")));
        assert!(!owns("Visual Studio Code", &window("devenv.exe", "x.rs")));
        // One window of a program.
        assert!(owns(
            "chrome: youtube",
            &window("chrome.exe", "Cats - YouTube")
        ));
        assert!(!owns("chrome: youtube", &window("chrome.exe", "News")));
        // A Store app: by its id, or by its frame's title while it's minimized.
        let music = find("Apple Music", &apps);
        let w = window("AMPLibraryAgent.exe", "Apple Music");
        assert!(music.owns(&w, |_| Some("appleinc.applemusicwin_nz!app".into())));
        assert!(!music.owns(&w, |_| Some("Other!App".into())));
        assert!(!music.owns(&w, none));
        let frame = window("ApplicationFrameHost.exe", "Apple Music");
        assert!(music.owns(&frame, none));
    }

    #[test]
    fn an_app_is_named_not_pointed_at() {
        assert!(check("spotify").is_ok());
        assert!(check("Visual Studio Code").is_ok());
        assert!(check("PL/SQL Developer").is_ok());
        assert!(check("  ").is_err());
        assert!(check("C:\\Apps\\x.exe").is_err());
        assert!(check("\\\\host\\x.exe").is_err());
    }
}
