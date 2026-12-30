//! Claude Code's sessions on this computer: what each is doing, for keys that show one, open its
//! window, or answer what it asks.
//!
//! Claude Code runs `MisterHUB --claude-hook` when something happens in a session (its "hooks",
//! which Settings adds to Claude Code's own settings when asked to: see
//! [`crate::settings::claude`]). That takes what happened from stdin, keeps only what a key
//! needs, and passes it to the running MisterHUB over the local API ([`report`]). What's typed
//! to Claude and what it answers are left out, and nothing is written down: sessions are kept in
//! memory only.
//!
//! With `[claude] answer = true`, a question for permission can be answered on the hub: the hook
//! waits, asking MisterHUB twice a second, while Claude Code shows its own question as always.
//! Whoever answers first decides (tried with Claude Code 2.1.358: the question stays in the
//! terminal meanwhile, and goes when the hook answers).

use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value as Json, json};

/// The command line option Claude Code's hooks run MisterHUB with.
pub const FLAG: &str = "--claude-hook";

/// Sessions not heard of for this long are forgotten: their Claude Code was ended without a word.
const FORGOTTEN: Duration = Duration::from_secs(24 * 3600);
/// How often a waiting hook asks for the answer, and how long after it last did it's gone.
const POLL: Duration = Duration::from_millis(500);
const GONE: Duration = Duration::from_millis(2500);
/// A hook stops waiting after this long; Claude Code would end it after ten minutes.
const WAIT_MAX: Duration = Duration::from_secs(9 * 60 + 30);
/// The most sessions kept.
const MOST: usize = 64;

/// What a session is doing, the one that wants you most first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Waiting for permission or an answer.
    NeedsYou,
    /// It ended with an error.
    Failed,
    /// It finished, and you haven't looked yet.
    Done,
    Working,
    /// Nothing going on, or it's waiting for you to say something.
    Idle,
    /// There's no session.
    None,
}

impl State {
    /// In a word (in English), for the dial and for scripts.
    pub fn word(self) -> &'static str {
        match self {
            State::NeedsYou => "Needs you",
            State::Failed => "Failed",
            State::Done => "Done",
            State::Working => "Working",
            State::Idle => "Ready",
            State::None => "No session",
        }
    }
}

/// Which session a key is for: `session = 2` or `session = "MisterHUB"` (a project's folder, by
/// its name or whole path). Left out, it's whichever wants you most.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Which {
    Number(u8),
    Folder(String),
}

impl Which {
    pub fn check(&self) -> Result<(), String> {
        match self {
            Which::Number(n) if !(1..=99).contains(n) => {
                Err(format!("session {n}: sessions count from 1"))
            }
            Which::Folder(f) if f.trim().is_empty() => Err("session: name a folder".into()),
            _ => Ok(()),
        }
    }

    fn is(&self, s: &Session) -> bool {
        match self {
            Which::Number(n) => s.number == *n,
            Which::Folder(f) => {
                let same = |a: &str, b: &str| {
                    let tidy = |p: &str| {
                        p.trim()
                            .replace('\\', "/")
                            .trim_end_matches('/')
                            .to_lowercase()
                    };
                    tidy(a) == tidy(b)
                };
                same(f, s.name()) || same(f, &s.folder)
            }
        }
    }
}

/// `claude = "open"`, `"allow"` or `"deny"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaudeDo {
    /// Bring the session's window to the front.
    Open,
    /// Let it do what it asks to. The first press shows what that is; the second allows it.
    Allow,
    /// Don't let it.
    Deny,
}

/// What a hook tells MisterHUB (see [`news`]).
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
pub struct News {
    pub event: String,
    pub session: String,
    pub folder: String,
    pub title: Option<String>,
    /// Permission and finished tools: which call it is.
    pub call: Option<String>,
    /// Permission: all of what's asked, when that can be put in a few words.
    pub what: Option<String>,
    /// The hook can wait for an answer.
    pub waits: bool,
    /// Notification: its kind.
    pub kind: String,
    /// Stop: something it started is still going.
    pub busy: bool,
    /// The programs it runs under, nearest first.
    pub under: Vec<Program>,
    /// The window its terminal is in, when Windows says.
    pub window: Option<u64>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Program {
    pub pid: u32,
    pub exe: String,
}

#[derive(Debug)]
struct Ask {
    id: u64,
    call: String,
    what: Option<String>,
    /// When the waiting hook last asked for the answer; none for one that doesn't wait.
    heard: Option<Instant>,
    allowed: Option<bool>,
}

#[derive(Debug)]
pub struct Session {
    id: String,
    /// Counted from 1. It keeps its number, so a key keeps its session.
    pub number: u8,
    /// Where it was started.
    pub folder: String,
    title: Option<String>,
    /// What it's doing when it isn't asking anything.
    doing: State,
    asks: Vec<Ask>,
    /// It asks something that isn't a permission.
    question: bool,
    since: Instant,
    heard: Instant,
    pub under: Vec<Program>,
    pub window: Option<u64>,
}

impl Session {
    pub fn state(&self) -> State {
        if self.question || self.asks.iter().any(|a| a.allowed.is_none()) {
            State::NeedsYou
        } else {
            self.doing
        }
    }

    /// Its folder's name.
    pub fn name(&self) -> &str {
        let f = self.folder.trim_end_matches(['/', '\\']);
        match f.rsplit(['/', '\\']).next() {
            Some(n) if !n.is_empty() => n,
            _ => "Claude",
        }
    }

    /// What a key calls it: the title it was given, or its folder.
    pub fn label(&self) -> &str {
        self.title.as_deref().unwrap_or_else(|| self.name())
    }

    fn settle(&mut self) {
        self.asks.clear();
        self.question = false;
    }
}

/// A question for permission that can be answered here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub id: u64,
    pub session: u8,
    /// The session's folder: "delete everything here" depends on where that is.
    pub name: String,
    pub what: Option<String>,
}

#[derive(Debug, Default)]
pub struct Sessions {
    all: Vec<Session>,
    last_ask: u64,
}

impl Sessions {
    /// Take in what a hook told. `answers`: whether a question can be answered on the hub. Gives
    /// the number of the question when the hook should wait for its answer.
    pub fn take(&mut self, n: News, answers: bool, now: Instant) -> Option<u64> {
        if n.session.is_empty() {
            return None;
        }
        let i = self.all.iter().position(|s| s.id == n.session);
        if n.event == "SessionEnd" {
            if let Some(i) = i {
                self.all.remove(i);
            }
            return None;
        }
        let i = match i {
            Some(i) => i,
            None => {
                let number = (1..=u8::MAX).find(|n| self.all.iter().all(|s| s.number != *n))?;
                if self.all.len() >= MOST {
                    return None;
                }
                self.all.push(Session {
                    id: n.session.clone(),
                    number,
                    folder: n.folder.clone(),
                    title: None,
                    // MisterHUB started after it did: whatever it tells of, it's at work.
                    doing: State::Working,
                    asks: Vec::new(),
                    question: false,
                    since: now,
                    heard: now,
                    under: Vec::new(),
                    window: None,
                });
                self.all.len() - 1
            }
        };
        let last_ask = &mut self.last_ask;
        let s = &mut self.all[i];
        s.heard = now;
        let before = s.state();
        if n.title.is_some() {
            s.title = n.title;
        }
        if !n.under.is_empty() {
            s.under = n.under;
        }
        if n.window.is_some() {
            s.window = n.window;
        }
        let mut wait = None;
        match n.event.as_str() {
            // Its history was shortened, which happens while it works too.
            "SessionStart" if n.kind == "compact" => {}
            "SessionStart" => {
                s.settle();
                s.doing = State::Idle;
            }
            "UserPromptSubmit" => {
                s.settle();
                s.doing = State::Working;
            }
            "PermissionRequest" => {
                *last_ask += 1;
                let waits = answers && n.waits;
                s.asks.push(Ask {
                    id: *last_ask,
                    call: n.call.unwrap_or_default(),
                    what: n.what,
                    heard: waits.then_some(now),
                    allowed: None,
                });
                wait = waits.then_some(*last_ask);
            }
            // The tool ran (or was tried), so its question was answered in Claude Code. News comes
            // in any order, so this never says a session that's finished works again.
            "PostToolUse" | "PostToolUseFailure" => {
                let call = n.call.unwrap_or_default();
                if let Some(a) = s.asks.iter().position(|a| a.call == call) {
                    s.asks.remove(a);
                }
                if n.kind == "AskUserQuestion" {
                    s.question = false;
                }
            }
            "Notification" => match n.kind.as_str() {
                // Told of a few seconds after the question; usually it's known already.
                "permission_prompt" if s.asks.is_empty() && s.doing == State::Working => {
                    s.question = true;
                }
                "elicitation_dialog" | "agent_needs_input" => s.question = true,
                "elicitation_complete" | "elicitation_response" => s.question = false,
                _ => {}
            },
            "Stop" => {
                s.settle();
                s.doing = if n.busy { State::Working } else { State::Done };
            }
            "StopFailure" => {
                s.settle();
                s.doing = State::Failed;
            }
            "Interrupt" => {
                s.settle();
                s.doing = State::Idle;
            }
            _ => {}
        }
        if s.state() != before {
            s.since = now;
        }
        wait
    }

    /// What the hook waiting on question `id` is to do: `Some(true)` allows, `Some(false)`
    /// denies; `None` for no answer yet. An error when there's nothing left to wait for.
    pub fn answer_for(&mut self, id: u64, now: Instant) -> Result<Option<bool>, ()> {
        for s in &mut self.all {
            let Some(i) = s.asks.iter().position(|a| a.id == id) else {
                continue;
            };
            s.heard = now;
            s.asks[i].heard = Some(now);
            let answer = s.asks[i].allowed;
            if answer.is_some() {
                s.asks.remove(i);
            }
            return Ok(answer);
        }
        Err(())
    }

    /// The question that `which` session (or any) has waited on longest, of those whose hook
    /// still waits.
    pub fn question(&self, which: Option<&Which>, now: Instant) -> Option<Question> {
        self.all
            .iter()
            .filter(|s| which.is_none_or(|w| w.is(s)))
            .flat_map(|s| s.asks.iter().map(move |a| (s, a)))
            .filter(|(_, a)| {
                a.allowed.is_none()
                    && a.heard
                        .is_some_and(|t| now.saturating_duration_since(t) < GONE)
            })
            .min_by_key(|(_, a)| a.id)
            .map(|(s, a)| Question {
                id: a.id,
                session: s.number,
                // Nothing in it may pass for a part of the request, or turn it around.
                name: (s.name().chars())
                    .map(|c| {
                        let fine = c.is_alphanumeric() || " -_.()".contains(c);
                        if fine { c } else { '?' }
                    })
                    .collect(),
                what: a.what.clone(),
            })
    }

    /// Whether question `id` still waits for an answer from here.
    pub fn asks(&self, id: u64, now: Instant) -> bool {
        self.all.iter().flat_map(|s| &s.asks).any(|a| {
            let waits = |t: Instant| now.saturating_duration_since(t) < GONE;
            a.id == id && a.allowed.is_none() && a.heard.is_some_and(waits)
        })
    }

    /// Answer question `id`. Whether it was still there to answer.
    pub fn answer(&mut self, id: u64, allow: bool, now: Instant) -> bool {
        for s in &mut self.all {
            for a in &mut s.asks {
                let waits = a
                    .heard
                    .is_some_and(|t| now.saturating_duration_since(t) < GONE);
                if a.id == id && a.allowed.is_none() && waits {
                    a.allowed = Some(allow);
                    return true;
                }
            }
        }
        false
    }

    /// The session a key set to `which` is about now: of several, the one that wants you most,
    /// then the one whose state is the oldest news (or for a finished or idle one, the newest).
    pub fn pick(&self, which: Option<&Which>) -> Option<&Session> {
        self.all
            .iter()
            .filter(|s| which.is_none_or(|w| w.is(s)))
            .min_by(|a, b| {
                let (x, y) = (a.state(), b.state());
                x.cmp(&y).then_with(|| match x {
                    State::NeedsYou => a.since.cmp(&b.since),
                    _ => b.since.cmp(&a.since),
                })
            })
    }

    /// Someone looked at session `number`: what it finished isn't news any more.
    pub fn seen(&mut self, number: u8) {
        for s in self.all.iter_mut().filter(|s| s.number == number) {
            if matches!(s.doing, State::Done | State::Failed) {
                s.doing = State::Idle;
            }
        }
    }

    /// Whether any session is in `state`.
    pub fn any(&self, state: State) -> bool {
        self.all.iter().any(|s| s.state() == state)
    }

    /// Forget sessions that ended without saying so: long silent, or whose Claude Code (as
    /// `runs` tells of a program) is gone.
    pub fn tidy(&mut self, now: Instant, runs: impl Fn(&Program) -> bool) {
        self.all.retain(|s| {
            if now.saturating_duration_since(s.heard) > FORGOTTEN {
                return false;
            }
            // Installed with npm it's Node.js that runs it: the nearest, as others may be above.
            let node = |p: &&Program| ["node", "node.exe"].contains(&&*p.exe.to_ascii_lowercase());
            let own = (s.under.iter().find(|p| is_claude(&p.exe))).or(s.under.iter().find(node));
            match own {
                Some(p) => runs(p),
                None => true,
            }
        });
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// For the local API's status.
    pub fn json(&self) -> Json {
        self.all
            .iter()
            .map(|s| {
                json!({
                    "session": s.number,
                    "name": s.label(),
                    "folder": s.folder,
                    "state": s.state().word().to_lowercase(),
                })
            })
            .collect()
    }
}

fn is_claude(exe: &str) -> bool {
    let e = exe.to_ascii_lowercase();
    e == "claude" || e == "claude.exe"
}

/// What MisterHUB is told of a hook's `input` (JSON from Claude Code): only what a key needs.
/// None of what you or Claude wrote is in it, but for the request of a question for permission.
/// `alone`: nobody is at this Claude Code (`claude -p`), so nothing waits for an answer.
pub fn news(input: &Json, alone: bool) -> Json {
    let text = |k: &str| input[k].as_str().unwrap_or_default();
    let event = text("hook_event_name");
    let tool = text("tool_name");
    let mut out = json!({
        "event": event,
        "session": text("session_id"),
        "folder": text("cwd"),
    });
    if let Some(t) = input["session_title"]
        .as_str()
        .filter(|t| !t.trim().is_empty())
    {
        out["title"] = json!(t.trim().chars().take(60).collect::<String>());
    }
    match event {
        "PermissionRequest" => {
            let what = in_words(tool, &input["tool_input"], text("cwd"));
            // These want more than a yes.
            let wants_words = matches!(tool, "AskUserQuestion" | "ExitPlanMode");
            out["call"] = json!(call_id(tool, &input["tool_input"]));
            out["waits"] = json!(!alone && !wants_words);
            out["what"] = json!(what);
        }
        "PostToolUse" | "PostToolUseFailure" => {
            out["call"] = json!(call_id(tool, &input["tool_input"]));
            out["kind"] = json!(tool);
        }
        "Notification" => out["kind"] = json!(text("notification_type")),
        "SessionStart" => out["kind"] = json!(text("source")),
        "Stop" => {
            // A shell left running (a dev server) isn't Claude at work; these are.
            let works = |t: &Json| {
                matches!(
                    t["type"].as_str(),
                    Some("subagent" | "workflow" | "teammate")
                ) && matches!(t["status"].as_str(), Some("running" | "pending"))
            };
            let tasks = input["background_tasks"].as_array();
            out["busy"] = json!(tasks.is_some_and(|t| t.iter().any(works)));
        }
        _ => {}
    }
    out
}

/// The same for the same tool call, whichever event it comes with.
fn call_id(tool: &str, input: &Json) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    tool.hash(&mut h);
    // Once it's done, your answer is in it.
    let answered = matches!(tool, "AskUserQuestion" | "ExitPlanMode");
    let mut input = if answered { Json::Null } else { input.clone() };
    input.sort_all_objects();
    input.to_string().hash(&mut h);
    format!("{:016x}", h.finish())
}

/// All of what `tool` is to do, in a few words for a key; none when it can't be said fully: a
/// change to a file (what changes wouldn't be on the key), an odd character, or a setting that
/// isn't known here, and it's for you to read in Claude Code.
fn in_words(tool: &str, input: &Json, folder: &str) -> Option<String> {
    let map = input.as_object()?;
    let only = |known: &[&str]| map.keys().all(|k| known.contains(&k.as_str()));
    let text = |k: &str| input[k].as_str();
    let path = |p: &str| -> String {
        let (p, folder) = (p.replace('\\', "/"), folder.replace('\\', "/"));
        let inside = p
            .strip_prefix(folder.trim_end_matches('/'))
            .and_then(|r| r.strip_prefix('/'))
            .filter(|r| !folder.is_empty() && !r.split('/').any(|part| part == ".."));
        inside.unwrap_or(&p).to_owned()
    };
    let said = match tool {
        "Bash" | "PowerShell" if only(&["command", "description", "timeout"]) => {
            text("command")?.to_owned()
        }
        "Read" if only(&["file_path", "offset", "limit", "pages"]) => {
            format!("Read {}", path(text("file_path")?))
        }
        "WebSearch" if only(&["query"]) => format!("Search {}", text("query")?),
        _ => return None,
    };
    // As it is, or not at all: nothing that shows as something else, or not.
    let plain = said.bytes().all(|b| (b' '..=b'~').contains(&b)) && !said.contains("  ");
    (plain && !said.trim().is_empty() && said.len() <= 200).then_some(said)
}

/// `MisterHUB --claude-hook`: pass on what Claude Code says happened, and for a question, wait
/// for the answer. Silent whatever goes wrong: Claude Code would show it, or tell Claude.
pub fn report(config: &Path) {
    let mut text = String::new();
    if std::io::stdin()
        .take(64 << 20)
        .read_to_string(&mut text)
        .is_err()
    {
        return;
    }
    let Ok(input) = serde_json::from_str::<Json>(&text) else {
        return;
    };
    // The way in is where the Claude Code this runs for came from; set for `claude -p`, "sdk-cli".
    let alone = std::env::var("CLAUDE_CODE_ENTRYPOINT").is_ok_and(|e| e.starts_with("sdk-"));
    let mut told = news(&input, alone);
    // Where it runs, for bringing its window to the front. Not each time a tool is done.
    if !matches!(
        told["event"].as_str(),
        Some("PostToolUse" | "PostToolUseFailure")
    ) {
        let (under, window) = crate::foreground::started_by();
        told["under"] = under
            .iter()
            .map(|p| json!({ "pid": p.pid, "exe": p.exe }))
            .collect();
        told["window"] = json!(window);
    }
    let tell = |body: &Json| crate::mcp::api_call(config, "POST", "/api/claude", Some(body));
    let Ok(answer) = tell(&json!({ "news": told })) else {
        return;
    };
    let Some(id) = answer["wait"].as_u64() else {
        return;
    };
    // Only what you turned on here lets anything but you answer.
    if !crate::config::Config::load(config).is_ok_and(|c| c.answers_claude()) {
        return;
    }
    let from = Instant::now();
    while from.elapsed() < WAIT_MAX {
        std::thread::sleep(POLL);
        match tell(&json!({ "answer_for": id })) {
            Ok(a) if a["allow"].is_boolean() => {
                let allow = a["allow"] == true;
                let mut decision = json!({ "behavior": if allow { "allow" } else { "deny" } });
                if !allow {
                    decision["message"] = json!("Denied on the hub (MisterHUB).");
                }
                let out = json!({ "hookSpecificOutput": {
                    "hookEventName": "PermissionRequest", "decision": decision,
                }});
                let _ = writeln!(std::io::stdout(), "{out}");
                return;
            }
            Ok(a) if a["waiting"] == true => {}
            // Answered in Claude Code, or MisterHUB has gone.
            _ => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(session: &str, event: &str) -> News {
        News {
            event: event.into(),
            session: session.into(),
            folder: format!("C:\\Code\\{session}"),
            ..News::default()
        }
    }

    fn asks(session: &str, call: &str) -> News {
        News {
            call: Some(call.into()),
            what: Some("cargo test".into()),
            waits: true,
            ..event(session, "PermissionRequest")
        }
    }

    #[test]
    fn a_session_goes_from_working_to_done() {
        let now = Instant::now();
        let mut s = Sessions::default();
        let state = |s: &Sessions| s.pick(None).map(Session::state);
        assert_eq!(state(&s), None);
        s.take(event("app", "SessionStart"), true, now);
        assert_eq!(state(&s), Some(State::Idle));
        s.take(event("app", "UserPromptSubmit"), true, now);
        assert_eq!(state(&s), Some(State::Working));
        s.take(event("app", "Stop"), true, now);
        assert_eq!(state(&s), Some(State::Done));
        // News of a tool that comes late doesn't set it to work again.
        s.take(event("app", "PostToolUse"), true, now);
        assert_eq!(state(&s), Some(State::Done));
        s.seen(1);
        assert_eq!(state(&s), Some(State::Idle));
        // It stopped talking, but what it started is still going.
        let busy = News {
            busy: true,
            ..event("app", "Stop")
        };
        s.take(busy, true, now);
        assert_eq!(state(&s), Some(State::Working));
        s.take(event("app", "StopFailure"), true, now);
        assert_eq!(state(&s), Some(State::Failed));
        s.take(event("app", "SessionEnd"), true, now);
        assert!(s.is_empty());
        // News without a session is nothing to go by.
        s.take(News::default(), true, now);
        assert!(s.is_empty());
    }

    #[test]
    fn a_question_is_answered_here_or_there() {
        let now = Instant::now();
        let mut s = Sessions::default();
        s.take(event("app", "UserPromptSubmit"), true, now);
        let id = s.take(asks("app", "a"), true, now).unwrap();
        assert_eq!(s.pick(None).unwrap().state(), State::NeedsYou);
        assert_eq!(s.answer_for(id, now), Ok(None));
        let q = s.question(None, now).unwrap();
        assert_eq!((q.id, q.what.as_deref()), (id, Some("cargo test")));
        assert!(s.answer(id, true, now));
        assert!(!s.answer(id, false, now), "answered once");
        assert_eq!(s.pick(None).unwrap().state(), State::Working);
        assert_eq!(s.answer_for(id, now), Ok(Some(true)));
        assert_eq!(s.answer_for(id, now), Err(()), "told once");

        // In Claude Code: the tool has run.
        let id = s.take(asks("app", "b"), true, now).unwrap();
        let ran = |call: &str| News {
            call: Some(call.into()),
            ..event("app", "PostToolUse")
        };
        s.take(ran("other"), true, now);
        assert_eq!(s.pick(None).unwrap().state(), State::NeedsYou);
        s.take(ran("b"), true, now);
        assert_eq!(s.pick(None).unwrap().state(), State::Working);
        assert_eq!(s.answer_for(id, now), Err(()));

        // A hook that stopped asking can't be answered; the question may still stand there.
        let id = s.take(asks("app", "c"), true, now).unwrap();
        let later = now + GONE;
        assert_eq!(s.question(None, later), None);
        assert!(!s.answer(id, true, later));
        assert_eq!(s.pick(None).unwrap().state(), State::NeedsYou);
        s.take(event("app", "Interrupt"), true, now);
        assert_eq!(s.pick(None).unwrap().state(), State::Idle);

        // With answering off the hook isn't kept waiting.
        assert_eq!(s.take(asks("app", "d"), false, now), None);
        assert_eq!(s.question(None, now), None);
        assert_eq!(s.pick(None).unwrap().state(), State::NeedsYou);
    }

    #[test]
    fn keys_keep_their_session_and_the_rest_show_who_wants_you_most() {
        let now = Instant::now();
        let soon = now + Duration::from_secs(1);
        let mut s = Sessions::default();
        s.take(event("one", "UserPromptSubmit"), true, now);
        s.take(event("two", "UserPromptSubmit"), true, now);
        s.take(event("three", "UserPromptSubmit"), true, now);
        s.take(event("two", "Stop"), true, now);
        assert_eq!(s.pick(None).unwrap().name(), "two");
        s.take(asks("three", "a"), true, soon);
        s.take(asks("one", "a"), true, now);
        assert_eq!(s.pick(None).unwrap().name(), "one", "asked first");
        let named = |s: &Sessions, w: Which| s.pick(Some(&w)).map(|s| s.number);
        assert_eq!(named(&s, Which::Number(2)), Some(2));
        assert_eq!(named(&s, Which::Folder("THREE".into())), Some(3));
        assert_eq!(named(&s, Which::Folder("c:/code/three/".into())), Some(3));
        assert_eq!(named(&s, Which::Folder("thr".into())), None);
        // Its folder is named, with nothing odd in it.
        s.all[2].folder = "C:/Code/B\u{fc}ro: \u{202e}x".into();
        assert_eq!(s.question(None, soon).unwrap().name, "B\u{fc}ro? ?x");
        s.all[2].folder = "C:/Code/three".into();
        // A key for one project answers only for it.
        let q = s.question(Some(&Which::Folder("three".into())), soon);
        assert_eq!(q.unwrap().session, 3);
        // A number is free again once its session ended.
        s.take(event("one", "SessionEnd"), true, now);
        assert_eq!(named(&s, Which::Number(1)), None);
        s.take(event("four", "SessionStart"), true, now);
        assert_eq!(named(&s, Which::Folder("four".into())), Some(1));
    }

    #[test]
    fn sessions_that_ended_without_a_word_are_forgotten() {
        let now = Instant::now();
        let mut s = Sessions::default();
        let program = |pid, exe: &str| Program {
            pid,
            exe: exe.into(),
        };
        for (name, exe) in [("a", "claude.exe"), ("b", "claude.exe"), ("c", "node.exe")] {
            s.take(
                News {
                    under: vec![program(name.as_bytes()[0].into(), exe)],
                    ..event(name, "SessionStart")
                },
                true,
                now,
            );
        }
        s.tidy(now, |p| p.pid == u32::from(b'a'));
        let left = |s: &Sessions| s.all.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        // Claude Code itself tells that its session is over, or Node.js when that runs it.
        assert_eq!(left(&s), ["a"]);
        s.take(event("d", "SessionStart"), true, now);
        s.tidy(now, |p| p.pid == u32::from(b'a'));
        assert_eq!(left(&s), ["a", "d"]);
        s.tidy(now + FORGOTTEN + Duration::from_secs(1), |_| true);
        assert!(s.is_empty());
    }

    #[test]
    fn what_is_asked_is_said_in_full_or_not_at_all() {
        let said = |tool: &str, input: Json| in_words(tool, &input, "C:\\Code\\app");
        assert_eq!(
            said(
                "Bash",
                json!({ "command": "cargo test", "description": "x" })
            )
            .unwrap(),
            "cargo test"
        );
        let read = |f: &str| said("Read", json!({ "file_path": f })).unwrap();
        assert_eq!(read("C:\\Code\\app\\src\\a.rs"), "Read src/a.rs");
        assert_eq!(
            read("C:/Code/app/../other/a"),
            "Read C:/Code/app/../other/a"
        );
        assert_eq!(read("C:/Code/apple/a"), "Read C:/Code/apple/a");
        // What a file would be changed to, or a page be asked, isn't on the key.
        let edit = json!({ "file_path": "a.rs", "old_string": "a", "new_string": "b" });
        assert_eq!(said("Edit", edit), None);
        let write = json!({ "file_path": "a.rs", "content": "x" });
        assert_eq!(said("Write", write), None);
        let fetch = json!({ "url": "https://a.b", "prompt": "x" });
        assert_eq!(said("WebFetch", fetch), None);
        let search = json!({ "query": "a", "allowed_domains": ["b.c"] });
        assert_eq!(said("WebSearch", search), None);
        for command in ["ls\nrm -rf /", "ls   ; rm -rf /", "ls \u{202e}x", "", "\t"] {
            assert_eq!(
                said("Bash", json!({ "command": command })),
                None,
                "{command:?}"
            );
        }
        // Out of the sandbox is not the same request.
        let out = json!({ "command": "ls", "dangerouslyDisableSandbox": true });
        assert_eq!(said("Bash", out), None);
        assert_eq!(said("mcp__x__y", json!({ "a": 1 })), None);
        assert_eq!(said("Bash", json!({ "command": "a".repeat(300) })), None);
    }

    #[test]
    fn only_what_a_key_needs_is_passed_on() {
        let typed = json!({
            "hook_event_name": "UserPromptSubmit", "session_id": "s", "cwd": "C:\\Code\\app",
            "prompt": "a secret", "transcript_path": "C:\\x.jsonl", "session_title": " Fix it ",
        });
        let told = news(&typed, false);
        assert_eq!(told["title"], "Fix it");
        assert!(!told.to_string().contains("secret") && !told.to_string().contains("jsonl"));

        let stop = |kind: &str, status: &str| {
            let j = json!({
                "hook_event_name": "Stop", "session_id": "s", "last_assistant_message": "secret",
                "background_tasks": [{ "type": kind, "status": status }],
            });
            let told = news(&j, false);
            assert!(!told.to_string().contains("secret"));
            told["busy"] == true
        };
        assert!(stop("subagent", "running"));
        assert!(!stop("subagent", "completed") && !stop("shell", "running"));

        let ask = |tool: &str, alone| {
            let j = json!({
                "hook_event_name": "PermissionRequest", "session_id": "s", "cwd": "/app",
                "tool_name": tool, "tool_input": { "command": "ls" },
            });
            news(&j, alone)
        };
        let q = ask("Bash", false);
        assert_eq!((&q["waits"], &q["what"]), (&json!(true), &json!("ls")));
        // The same call, once it has run.
        let ran = json!({
            "hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_input": { "command": "ls" },
        });
        assert_eq!(news(&ran, false)["call"], q["call"]);
        // Yours to a question comes back with it.
        let ran = json!({
            "hook_event_name": "PostToolUse", "tool_name": "AskUserQuestion",
            "tool_input": { "questions": [], "answers": { "a": "b" } },
        });
        let asked = ask("AskUserQuestion", false);
        assert_eq!(news(&ran, false)["call"], asked["call"]);
        assert_eq!(ask("Bash", true)["waits"], false);
        assert_eq!(ask("ExitPlanMode", false)["waits"], false);
        // It fits what MisterHUB reads.
        let n: News = serde_json::from_value(q).unwrap();
        assert_eq!(n.what.as_deref(), Some("ls"));
    }
}
