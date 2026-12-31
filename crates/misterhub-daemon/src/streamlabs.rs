//! Streamlabs Desktop, through the API it opens to programs on the same computer: JSON-RPC over
//! a local connection, a message a line. It asks no password of them, so there is nothing to
//! set up. MisterHUB keeps a copy of what's in it (scenes, sources, sound) and what's on, which
//! its news keeps up to date.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde_json::{Value as Json, json};

use crate::config::{SlDo, SlVerb};
use crate::link::{Keeper, Link, Refused};
use crate::log;

/// Where it listens, always: only this computer can reach it.
const ADDRESS: &str = "127.0.0.1:28194";

/// How long it gets to answer.
const ANSWER: Duration = Duration::from_secs(5);
/// How long a read waits for news.
const READ_WAIT: Duration = Duration::from_millis(10);
/// The longest message taken: everything in every scene comes in one.
const MAX: usize = 64 << 20;

#[derive(Debug, Default, Clone, PartialEq)]
struct Seen {
    connected: bool,
    streaming: bool,
    recording: bool,
    replay_buffer: bool,
    studio_mode: bool,
    /// The id of the scene on air.
    scene: String,
    scenes: Vec<Scene>,
    sounds: Vec<Sound>,
}

#[derive(Debug, Default, Clone, PartialEq)]
struct Scene {
    id: String,
    name: String,
    items: Vec<Item>,
}

/// A source in a scene.
#[derive(Debug, Default, Clone, PartialEq)]
struct Item {
    id: String,
    name: String,
    resource: String,
    visible: bool,
}

/// A source with sound.
#[derive(Debug, Default, Clone, PartialEq)]
struct Sound {
    id: String,
    name: String,
    resource: String,
    muted: bool,
}

pub const NAME: &str = "Streamlabs Desktop";

static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Mutex::default);
static KEEPER: Keeper<Conn> = Keeper::new();

fn seen() -> MutexGuard<'static, Seen> {
    SEEN.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn recording() -> bool {
    seen().recording
}

/// Whether there's a connection to Streamlabs Desktop, so what's said here is so.
pub fn connected() -> bool {
    seen().connected
}

pub fn streaming() -> bool {
    seen().streaming
}

/// Whether what `what` does is on: the scene is on air, the source shows or is muted.
pub fn on(what: &SlDo) -> bool {
    seen().is_on(what)
}

/// Follow Streamlabs Desktop, or stop.
pub fn watch(on: bool) {
    KEEPER.watch(on.then_some(ADDRESS));
}

pub fn act(what: &SlDo) {
    KEEPER.act(Do::Key(what.clone()));
}

/// Set a source's fader in the mixer, 0..=100.
pub fn set_volume(source: &str, level: u8) {
    KEEPER.act(Do::Level(source.to_owned(), level.min(100)));
}

/// What there is to choose from, for Settings: `scenes` with their `items`, and `sounds`.
pub fn lists() -> anyhow::Result<Json> {
    lists_at(ADDRESS)
}

fn lists_at(address: &str) -> anyhow::Result<Json> {
    let c = Conn::open(address)?;
    let names = |i: &[Item]| -> Vec<String> { i.iter().map(|i| i.name.clone()).collect() };
    Ok(json!({
        "scenes": c.state.scenes.iter()
            .map(|s| json!({ "name": s.name, "items": names(&s.items) })).collect::<Vec<_>>(),
        "sounds": c.state.sounds.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
    }))
}

impl Seen {
    /// The scene called `name`, or without one the one on air.
    fn scene(&self, name: Option<&str>) -> Option<&Scene> {
        self.scenes.iter().find(|s| match name {
            Some(n) => s.name == n,
            None => s.id == self.scene,
        })
    }

    fn is_on(&self, what: &SlDo) -> bool {
        match what {
            SlDo::Verb(v) => match v {
                SlVerb::Record => self.recording,
                SlVerb::Stream => self.streaming,
                SlVerb::ReplayBuffer => self.replay_buffer,
                SlVerb::StudioMode => self.studio_mode,
                SlVerb::Replay | SlVerb::Transition => false,
            },
            SlDo::Scene { scene } => self.scene(None).is_some_and(|s| s.name == *scene),
            SlDo::Mute { mute } => self.sounds.iter().any(|s| s.name == *mute && s.muted),
            SlDo::Source(s) => self
                .scene(s.scene.as_deref())
                .and_then(|sc| sc.items.iter().find(|i| i.name == s.source))
                .is_some_and(|i| i.visible == s.show.unwrap_or(true)),
        }
    }

    fn streaming_status(&mut self, s: &Json) {
        self.streaming = matches!(s.as_str(), Some("starting" | "live" | "reconnecting"));
    }

    fn recording_status(&mut self, s: &Json) {
        self.recording = matches!(s.as_str(), Some("starting" | "start" | "recording"));
    }

    fn replay_status(&mut self, s: &Json) {
        self.replay_buffer = matches!(s.as_str(), Some("running" | "saving"));
    }
}

fn text(v: &Json) -> String {
    v.as_str().unwrap_or("").to_owned()
}

enum Do {
    Key(SlDo),
    Level(String, u8),
}

struct Conn {
    tcp: TcpStream,
    /// What has come that isn't a whole message yet, and how much of it holds no line's end.
    buf: Vec<u8>,
    looked: usize,
    next_id: u64,
    state: Seen,
    /// The state changed since it was last shown to the rest of MisterHUB.
    changed: bool,
    /// Something was added, removed or renamed: when to ask for the lists again.
    stale: Option<Instant>,
}

/// What it's asked to tell of. Those that change what there is come with `true`.
const NEWS: [(&str, &str, bool); 13] = [
    ("StreamingService", "streamingStatusChange", false),
    ("StreamingService", "recordingStatusChange", false),
    ("StreamingService", "replayBufferStatusChange", false),
    ("TransitionsService", "studioModeChanged", false),
    ("ScenesService", "sceneSwitched", false),
    ("ScenesService", "sceneAdded", true),
    ("ScenesService", "sceneRemoved", true),
    ("ScenesService", "itemAdded", true),
    ("ScenesService", "itemRemoved", true),
    ("ScenesService", "itemUpdated", false),
    ("SourcesService", "sourceUpdated", false),
    ("SourcesService", "sourceRemoved", true),
    ("SceneCollectionsService", "collectionSwitched", true),
];

impl Conn {
    fn open(address: &str) -> anyhow::Result<Self> {
        let at: SocketAddr = address.parse()?;
        let tcp = TcpStream::connect_timeout(&at, Duration::from_secs(1))
            .ok()
            .context("Streamlabs Desktop isn't answering: is it open?")?;
        tcp.set_nodelay(true)?;
        tcp.set_write_timeout(Some(ANSWER))?;
        tcp.set_read_timeout(Some(READ_WAIT))?;
        let mut c = Self {
            tcp,
            buf: Vec::new(),
            looked: 0,
            next_id: 0,
            state: Seen {
                connected: true,
                ..Seen::default()
            },
            changed: true,
            stale: None,
        };
        // While it starts or loads scenes it turns requests down: that passes, so it's no
        // refusal to remember.
        c.begin().map_err(|e| anyhow::anyhow!("{e:#}"))?;
        Ok(c)
    }

    fn begin(&mut self) -> anyhow::Result<()> {
        // Its news first, so that nothing falls between it and how things stand.
        for (service, event, _) in NEWS {
            match self.call(service, event, json!([])) {
                Err(e) if !e.is::<Refused>() => return Err(e),
                _ => {}
            }
        }
        let s = self.call("StreamingService", "getModel", json!([]))?;
        self.state.streaming_status(&s["streamingStatus"]);
        self.state.recording_status(&s["recordingStatus"]);
        self.state.replay_status(&s["replayBufferStatus"]);
        let t = self.call("TransitionsService", "getModel", json!([]))?;
        self.state.studio_mode = t["studioMode"].as_bool() == Some(true);
        self.lists()
    }

    /// Ask what there is.
    fn lists(&mut self) -> anyhow::Result<()> {
        self.stale = None;
        let scenes = self.call("ScenesService", "getScenes", json!([]))?;
        self.state.scene = text(&self.call("ScenesService", "activeSceneId", json!([]))?);
        let sounds = self.call("AudioService", "getSources", json!([]))?;
        let list = |v: &Json| v.as_array().cloned().unwrap_or_default();
        self.state.scenes = list(&scenes)
            .iter()
            .map(|s| Scene {
                id: text(&s["id"]),
                name: text(&s["name"]),
                // A scene's nodes are its sources and the folders they're in.
                items: list(&s["nodes"])
                    .iter()
                    .filter(|n| n["sceneItemId"].is_string())
                    .map(|n| Item {
                        id: text(&n["sceneItemId"]),
                        name: text(&n["name"]),
                        resource: text(&n["resourceId"]),
                        visible: n["visible"].as_bool() == Some(true),
                    })
                    .collect(),
            })
            .collect();
        self.state.sounds = list(&sounds)
            .iter()
            .map(|s| Sound {
                id: text(&s["sourceId"]),
                name: text(&s["name"]),
                resource: text(&s["resourceId"]),
                muted: s["muted"].as_bool() == Some(true),
            })
            .collect();
        self.changed = true;
        Ok(())
    }

    /// Call `method` of `resource` and wait for the answer, taking in news meanwhile.
    fn call(&mut self, resource: &str, method: &str, args: Json) -> anyhow::Result<Json> {
        self.next_id += 1;
        let id = self.next_id;
        let mut line = json!({
            "jsonrpc": "2.0", "id": id, "method": method,
            "params": { "resource": resource, "args": args },
        })
        .to_string();
        line.push('\n');
        self.tcp.write_all(line.as_bytes())?;
        let until = Instant::now() + ANSWER;
        while Instant::now() < until {
            let Some(mut m) = self.message()? else {
                continue;
            };
            // Too busy to look at the request, it answers none in particular.
            let ours = m["id"].as_u64() == Some(id) || m["id"].is_null() && m["error"].is_object();
            if !ours {
                self.news(&m["result"]);
                continue;
            }
            if m["error"].is_object() {
                // The rest is where in its own code it went wrong.
                let said = m["error"]["message"].as_str().unwrap_or("it failed");
                let said = said.lines().next().unwrap_or(said).trim();
                return Err(Refused(format!("{method}: {said}")).into());
            }
            return Ok(m["result"].take());
        }
        bail!("it stopped answering");
    }

    /// The next message, or `None` when none has come in a moment.
    fn message(&mut self) -> anyhow::Result<Option<Json>> {
        loop {
            if let Some(at) = self.buf[self.looked..].iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=self.looked + at).collect();
                self.looked = 0;
                if line.trim_ascii().is_empty() {
                    continue;
                }
                return Ok(Some(
                    serde_json::from_slice(&line).context("it sent bad JSON")?,
                ));
            }
            self.looked = self.buf.len();
            if self.buf.len() > MAX {
                bail!("it sent more than expected");
            }
            let mut some = [0u8; 16 << 10];
            match self.tcp.read(&mut some) {
                Ok(0) => bail!("it closed"),
                Ok(n) => self.buf.extend_from_slice(&some[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(None);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Something happened there.
    fn news(&mut self, m: &Json) {
        if m["_type"] != "EVENT" {
            return;
        }
        let d = &m["data"];
        // Something asked for that took a while, and didn't work out.
        if m["isRejected"].as_bool() == Some(true) {
            let said = d["message"].as_str().or(d.as_str()).unwrap_or("it failed");
            log!("{NAME}: {said}");
            crate::trouble::tell(NAME, said);
            return;
        }
        let what = m["resourceId"].as_str().unwrap_or("");
        let Some((service, event)) = what.split_once('.') else {
            return;
        };
        self.changed = true;
        let s = &mut self.state;
        let mut stale = NEWS.iter().any(|n| n.0 == service && n.1 == event && n.2);
        match event {
            "streamingStatusChange" => s.streaming_status(d),
            "recordingStatusChange" => s.recording_status(d),
            "replayBufferStatusChange" => s.replay_status(d),
            "studioModeChanged" => s.studio_mode = d.as_bool() == Some(true),
            "sceneSwitched" => s.scene = text(&d["id"]),
            "itemUpdated" => {
                let id = d["sceneItemId"].as_str();
                let mut items = s.scenes.iter_mut().flat_map(|s| &mut s.items);
                match items.find(|i| Some(i.id.as_str()) == id) {
                    Some(i) => i.visible = d["visible"].as_bool() == Some(true),
                    None => stale = true,
                }
            }
            "sourceUpdated" => {
                let id = d["sourceId"].as_str().or(d["id"].as_str());
                if let Some(x) = s.sounds.iter_mut().find(|x| Some(x.id.as_str()) == id) {
                    if let Some(muted) = d["muted"].as_bool() {
                        x.muted = muted;
                    }
                    stale |= d["name"].as_str().is_some_and(|n| n != x.name);
                } else {
                    // New with sound, or a picture's news, which is none of this list's.
                    stale |= d["audio"].as_bool() == Some(true);
                }
            }
            _ => {}
        }
        if stale {
            // A whole collection of scenes comes in one by one: wait until it has.
            self.stale = Some(Instant::now() + Duration::from_millis(500));
        }
    }

    fn sound(&self, name: &str) -> anyhow::Result<Sound> {
        let found = self.state.sounds.iter().find(|s| s.name == name);
        Ok(found
            .cloned()
            .ok_or_else(|| Refused(format!("no source with sound is called “{name}”")))?)
    }

    fn key(&mut self, what: &SlDo) -> anyhow::Result<()> {
        let verb = |service: &'static str, method: &'static str| (service, method);
        match what {
            SlDo::Verb(v) => {
                let (service, method) = match v {
                    SlVerb::Record => verb("StreamingService", "toggleRecording"),
                    SlVerb::Stream => verb("StreamingService", "toggleStreaming"),
                    SlVerb::Replay => verb("StreamingService", "saveReplay"),
                    SlVerb::ReplayBuffer if self.state.replay_buffer => {
                        verb("StreamingService", "stopReplayBuffer")
                    }
                    SlVerb::ReplayBuffer => verb("StreamingService", "startReplayBuffer"),
                    SlVerb::StudioMode if self.state.studio_mode => {
                        verb("TransitionsService", "disableStudioMode")
                    }
                    SlVerb::StudioMode => verb("TransitionsService", "enableStudioMode"),
                    SlVerb::Transition => verb("TransitionsService", "executeStudioModeTransition"),
                };
                self.call(service, method, json!([]))?;
            }
            SlDo::Scene { scene } => {
                let id = self.state.scene(Some(scene)).map(|s| s.id.clone());
                let id = id.ok_or_else(|| Refused(format!("no scene is called “{scene}”")))?;
                self.call("ScenesService", "makeSceneActive", json!([id]))?;
            }
            SlDo::Mute { mute } => {
                let s = self.sound(mute)?;
                self.call(&s.resource, "setMuted", json!([!s.muted]))?;
            }
            SlDo::Source(s) => {
                let scene = self.state.scene(s.scene.as_deref());
                // One for each picture, when it streams both a wide and a tall one.
                let items: Vec<Item> = scene
                    .iter()
                    .flat_map(|sc| &sc.items)
                    .filter(|i| i.name == s.source)
                    .cloned()
                    .collect();
                let Some(first) = items.first() else {
                    let said = format!("no source called “{}” is in that scene", s.source);
                    return Err(Refused(said).into());
                };
                let show = s.show.unwrap_or(!first.visible);
                for i in &items {
                    self.call(&i.resource, "setVisibility", json!([show]))?;
                }
            }
        }
        Ok(())
    }

    fn show(&mut self) {
        if std::mem::take(&mut self.changed) {
            *seen() = self.state.clone();
        }
    }
}

impl Link for Conn {
    type Do = Do;
    const NAME: &'static str = NAME;

    fn connect(to: &str) -> anyhow::Result<Self> {
        let mut c = Self::open(to)?;
        c.show();
        Ok(c)
    }

    fn perform(&mut self, what: &Do) -> anyhow::Result<()> {
        match what {
            Do::Key(k) => self.key(k),
            Do::Level(source, level) => {
                let s = self.sound(source)?;
                let to = f64::from(*level) / 100.0;
                self.call(&s.resource, "setDeflection", json!([to]))
                    .map(drop)
            }
        }
    }

    fn pump(&mut self) -> anyhow::Result<()> {
        while let Some(m) = self.message()? {
            self.news(&m["result"]);
        }
        if self.stale.is_some_and(|at| Instant::now() >= at)
            && let Err(e) = self.lists()
        {
            if !e.is::<Refused>() {
                return Err(e);
            }
            // Still loading: again in a while.
            self.stale = Some(Instant::now() + Duration::from_secs(2));
        }
        self.show();
        Ok(())
    }

    fn lost() {
        *seen() = Seen::default();
    }

    fn replaces(new: &Do, old: &Do) -> bool {
        matches!((new, old), (Do::Level(a, _), Do::Level(b, _)) if a == b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ObsSource;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::Arc;

    /// What was called there: `resource.method(args)`.
    type Calls = Arc<Mutex<Vec<String>>>;

    /// A stand-in for Streamlabs Desktop, which tells of a change as it is made.
    fn stand_in() -> (String, Calls) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = server.local_addr().unwrap().to_string();
        let calls = Calls::default();
        let seen = calls.clone();
        std::thread::spawn(move || {
            let (tcp, _) = server.accept().unwrap();
            let mut out = tcp.try_clone().unwrap();
            for line in BufReader::new(tcp).lines().map_while(Result::ok) {
                let m: Json = serde_json::from_str(&line).unwrap();
                let resource = m["params"]["resource"].as_str().unwrap().to_owned();
                let method = m["method"].as_str().unwrap().to_owned();
                let args = m["params"]["args"].to_string();
                let item = |id: &str, name: &str, visible: bool| {
                    json!({ "sceneItemId": id, "name": name, "visible": visible,
                        "resourceId": format!("SceneItem[\"s1\", \"{id}\", \"x\"]") })
                };
                let event = |what: &str, data: Json| {
                    json!({ "jsonrpc": "2.0", "id": null, "result":
                        { "_type": "EVENT", "resourceId": what, "emitter": "STREAM", "data": data } })
                };
                let mut after = None;
                let result = match (resource.as_str(), method.as_str()) {
                    ("StreamingService", "getModel") => {
                        json!({ "streamingStatus": "offline", "recordingStatus": "recording", "replayBufferStatus": "offline" })
                    }
                    ("TransitionsService", "getModel") => json!({ "studioMode": false }),
                    ("ScenesService", "getScenes") => json!([
                        { "_type": "HELPER", "resourceId": "Scene[\"s1\"]", "id": "s1", "name": "Desk",
                          "nodes": [{ "id": "f1", "name": "Folder" }, item("i1", "Webcam", true)] },
                        { "_type": "HELPER", "resourceId": "Scene[\"s2\"]", "id": "s2", "name": "Gaming", "nodes": [] },
                    ]),
                    ("ScenesService", "activeSceneId") => json!("s1"),
                    ("AudioService", "getSources") => json!([
                        { "resourceId": "AudioSource[\"a1\"]", "sourceId": "a1", "name": "Mic/Aux", "muted": false },
                    ]),
                    ("ScenesService", "makeSceneActive") => {
                        after = Some(event("ScenesService.sceneSwitched", json!({ "id": "s2" })));
                        json!(true)
                    }
                    (_, "setMuted") => {
                        let d = json!({ "sourceId": "a1", "name": "Mic/Aux", "muted": true });
                        after = Some(event("SourcesService.sourceUpdated", d));
                        Json::Null
                    }
                    (_, "setVisibility") => {
                        after = Some(event(
                            "ScenesService.itemUpdated",
                            item("i1", "Webcam", false),
                        ));
                        Json::Null
                    }
                    ("StreamingService", "toggleStreaming") => {
                        after = Some(event(
                            "StreamingService.streamingStatusChange",
                            json!("starting"),
                        ));
                        json!({ "_type": "SUBSCRIPTION", "resourceId": "p", "emitter": "PROMISE" })
                    }
                    _ => Json::Null,
                };
                seen.lock()
                    .unwrap()
                    .push(format!("{resource}.{method}{args}"));
                let mut answer = json!({ "jsonrpc": "2.0", "id": m["id"], "result": result });
                if method == "saveReplay" {
                    answer = json!({ "jsonrpc": "2.0", "id": m["id"],
                        "error": { "code": -32000, "message": "Replay buffer is off\n at x.js:1" } });
                }
                // The news in the same go as the answer, as it may well come.
                let mut lines = format!("{answer}\n");
                if let Some(a) = after {
                    lines.push_str(&format!("{a}\n"));
                }
                if out.write_all(lines.as_bytes()).is_err() {
                    return;
                }
            }
        });
        (at, calls)
    }

    #[test]
    fn does_what_keys_ask_and_follows_what_is_on() {
        let (at, calls) = stand_in();
        let mut c = Conn::open(&at).unwrap();
        let scene = |s: &str| SlDo::Scene { scene: s.into() };
        let mic = SlDo::Mute {
            mute: "Mic/Aux".into(),
        };
        let cam = |scene: Option<&str>| {
            SlDo::Source(ObsSource {
                source: "Webcam".into(),
                scene: scene.map(Into::into),
                show: None,
            })
        };
        assert!(c.state.is_on(&SlDo::Verb(SlVerb::Record)));
        assert!(!c.state.is_on(&SlDo::Verb(SlVerb::Stream)));
        assert!(c.state.is_on(&scene("Desk")) && !c.state.is_on(&scene("Gaming")));
        assert!(c.state.is_on(&cam(None)) && !c.state.is_on(&mic));

        for what in [
            mic.clone(),
            cam(None),
            scene("Gaming"),
            SlDo::Verb(SlVerb::Stream),
        ] {
            c.key(&what).unwrap();
        }
        c.perform(&Do::Level("Mic/Aux".into(), 50)).unwrap();
        assert_eq!(
            calls.lock().unwrap()[NEWS.len() + 5..],
            [
                "AudioSource[\"a1\"].setMuted[true]",
                "SceneItem[\"s1\", \"i1\", \"x\"].setVisibility[false]",
                "ScenesService.makeSceneActive[\"s2\"]",
                "StreamingService.toggleStreaming[]",
                "AudioSource[\"a1\"].setDeflection[0.5]",
            ]
        );
        assert!(c.state.is_on(&mic) && c.state.is_on(&scene("Gaming")));
        assert!(c.state.is_on(&SlDo::Verb(SlVerb::Stream)));
        assert!(!c.state.is_on(&cam(Some("Desk"))));

        // What isn't there, or what it won't do, doesn't break the connection.
        for (what, said) in [
            (scene("Nope"), "no scene is called “Nope”"),
            // Not in the scene on air now.
            (cam(None), "no source called “Webcam” is in that scene"),
            (
                SlDo::Verb(SlVerb::Replay),
                "saveReplay: Replay buffer is off",
            ),
        ] {
            let e = c.key(&what).unwrap_err();
            assert!(e.is::<Refused>());
            assert_eq!(e.to_string(), said);
        }
        c.key(&mic).unwrap();
    }

    #[test]
    fn lists_what_there_is_and_says_when_it_is_closed() {
        let (at, _) = stand_in();
        assert_eq!(
            lists_at(&at).unwrap(),
            json!({ "scenes": [{ "name": "Desk", "items": ["Webcam"] }, { "name": "Gaming", "items": [] }], "sounds": ["Mic/Aux"] })
        );
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = free.local_addr().unwrap().to_string();
        drop(free);
        assert!(
            lists_at(&at)
                .unwrap_err()
                .to_string()
                .contains("is it open?")
        );
    }
}
