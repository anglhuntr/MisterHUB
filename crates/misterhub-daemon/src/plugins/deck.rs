//! The Stream Deck protocol, on the service's thread: which plugin actions are on show, what
//! each control sends them, what they draw, and where their settings are kept.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use image::{RgbImage, RgbaImage};
use serde_json::{Map, Value as Json, json};

use super::DEVICE_ID;
use super::draw::{self, Align, Flash, KeyLook};
use super::host::{self, ConnId, Host, Incoming, Who};
use super::install::{self, Package};
use super::manifest::{self, ActionDef, Launch, Plugin};
use crate::config::{Color, KnobPos, PluginAction, Profile};
use crate::log;
use crate::render::Renderer;

/// A control a plugin action can be on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place {
    Key(u8),
    Dial,
    Knob(KnobPos),
}

impl Place {
    fn coordinates(self) -> Json {
        let (column, row) = match self {
            Place::Key(k) => (k % 5, k / 5),
            Place::Dial => (0, 0),
            Place::Knob(KnobPos::Left) => (1, 0),
            Place::Knob(KnobPos::Middle) => (2, 0),
            Place::Knob(KnobPos::Right) => (3, 0),
        };
        json!({ "column": column, "row": row })
    }

    fn controller(self) -> &'static str {
        match self {
            Place::Key(_) => "Keypad",
            _ => "Encoder",
        }
    }
}

/// One action on show (or shown only for its settings page).
#[derive(Debug, Clone)]
struct Placed {
    place: Option<Place>,
    action: String,
    id: String,
    plugin: Option<String>,
}

/// What a plugin has set for one use of its action.
#[derive(Default)]
struct Face {
    state: usize,
    /// Per state; set by `setTitle`.
    titles: HashMap<usize, String>,
    /// Per state; set by `setImage`, as given (decoded when drawn).
    images: HashMap<usize, String>,
    feedback: Map<String, Json>,
    layout: Option<Vec<Json>>,
    flash: Option<(Flash, Instant)>,
}

const FLASH: Duration = Duration::from_millis(1500);
const SCAN_EVERY: Duration = Duration::from_secs(1);
const NODE_LOOK_EVERY: Duration = Duration::from_secs(10);

/// Settings plugins keep, in `plugin-settings.json`.
struct Store {
    path: PathBuf,
    data: Json,
}

impl Store {
    fn load(path: PathBuf) -> Self {
        let data = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Json>(&t).ok())
            .filter(Json::is_object)
            .unwrap_or_else(|| json!({}));
        Self { path, data }
    }

    fn get(&self, group: &str, key: &str) -> Json {
        match &self.data[group][key] {
            Json::Object(o) => Json::Object(o.clone()),
            _ => json!({}),
        }
    }

    fn set(&mut self, group: &str, key: &str, value: Json) {
        let value = if value.is_object() { value } else { json!({}) };
        if !self.data[group].is_object() {
            self.data[group] = json!({});
        }
        self.data[group][key] = value;
        // Plugins keep passwords and keys in their settings: only this account may read them.
        let tmp = self.path.with_extension("json.part");
        let text = serde_json::to_string_pretty(&self.data).unwrap_or_default();
        if crate::desktop::write_private(&tmp, text.as_bytes()).is_ok() {
            let _ = std::fs::rename(&tmp, &self.path);
        }
    }
}

/// Pictures drawn already, by plugin, source and size.
type Pictures = HashMap<(String, String, u32), Option<Arc<RgbaImage>>>;

pub struct Deck {
    config: PathBuf,
    host: Option<Host>,
    plugins: Vec<Plugin>,
    /// What the plugins folder looked like at the last scan.
    seen: Vec<(PathBuf, Option<SystemTime>)>,
    last_scan: Option<Instant>,
    /// When we last looked for Node.js for a plugin waiting for it.
    last_node_look: Option<Instant>,
    node: Option<(PathBuf, String)>,
    store: Store,
    placed: Vec<Placed>,
    /// Settings pages open for actions not on show.
    ghosts: HashSet<String>,
    faces: HashMap<String, Face>,
    /// Plugin UUID → its connection.
    conns: HashMap<String, ConnId>,
    /// Action id → its settings page's connection and the UUID that page registered with.
    inspectors: HashMap<String, (ConnId, String)>,
    /// Pictures decoded from the plugins' files, by plugin, name and size.
    pictures: RefCell<Pictures>,
    pressed: HashSet<Place>,
    status_dirty: bool,
    /// Per plugin: the minute its `logMessage`s are counted in, and how many so far.
    logged: HashMap<String, (Instant, u32)>,
}

/// A plugin's `logMessage`s kept a minute: enough to debug with, not to fill the disk.
const LOG_PER_MINUTE: u32 = 60;

impl Deck {
    pub fn new(config: &Path) -> Self {
        let host = match Host::start() {
            Ok(h) => Some(h),
            Err(e) => {
                log!("plugins: {e:#}");
                None
            }
        };
        Self {
            config: config.to_owned(),
            host,
            plugins: Vec::new(),
            seen: Vec::new(),
            last_scan: None,
            last_node_look: None,
            node: None,
            store: Store::load(super::settings_path(config)),
            placed: Vec::new(),
            ghosts: HashSet::new(),
            faces: HashMap::new(),
            conns: HashMap::new(),
            inspectors: HashMap::new(),
            pictures: RefCell::default(),
            pressed: HashSet::new(),
            status_dirty: true,
            logged: HashMap::new(),
        }
    }

    fn plugin_of(&self, action: &str) -> Option<&Plugin> {
        self.plugins.iter().find(|p| p.action(action).is_some())
    }

    fn def(&self, action: &str) -> Option<(&Plugin, &ActionDef)> {
        self.plugins
            .iter()
            .find_map(|p| p.action(action).map(|a| (p, a)))
    }

    /// The profile now on show: plugin actions that left get `willDisappear`, new ones
    /// `willAppear`.
    pub fn show(&mut self, profile: &Profile) {
        let mut next: Vec<Placed> = Vec::new();
        let mut add = |place: Place, pa: &PluginAction| {
            next.push(Placed {
                place: Some(place),
                action: pa.action.clone(),
                id: pa.id.clone(),
                plugin: None,
            })
        };
        for k in &profile.keys {
            if let Some(pa) = &k.plugin {
                add(Place::Key(k.key), pa);
            }
        }
        if let Some(pa) = &profile.dial.plugin {
            add(Place::Dial, pa);
        }
        for (pos, k) in &profile.knobs {
            if let Some(pa) = &k.plugin {
                add(Place::Knob(*pos), pa);
            }
        }
        for p in &mut next {
            p.plugin = self.plugin_of(&p.action).map(|pl| pl.uuid.clone());
        }
        let gone: Vec<Placed> = self
            .placed
            .iter()
            .filter(|old| {
                !next
                    .iter()
                    .any(|n| n.id == old.id && n.place == old.place && n.action == old.action)
            })
            .cloned()
            .collect();
        for old in &gone {
            self.send_ev("willDisappear", old);
            if !self.ghosts.contains(&old.id) {
                self.faces.remove(&old.id);
            }
        }
        let new: Vec<Placed> = next
            .iter()
            .filter(|n| {
                !self
                    .placed
                    .iter()
                    .any(|o| n.id == o.id && n.place == o.place && n.action == o.action)
            })
            .cloned()
            .collect();
        self.placed = next;
        self.pressed.clear();
        for n in &new {
            self.faces.entry(n.id.clone()).or_default();
            self.send_ev("willAppear", n);
        }
    }

    /// Scan for plugin changes, start and restart plugins, and handle what they sent. Returns
    /// the controls to draw again.
    pub fn tick(&mut self) -> Vec<Place> {
        let mut redraw = Vec::new();
        if self.host.is_none() {
            return redraw;
        }
        if self.last_scan.is_none_or(|t| t.elapsed() >= SCAN_EVERY) {
            self.last_scan = Some(Instant::now());
            redraw.extend(self.scan());
            let node = self.node.as_ref().map(|(p, _)| p.clone());
            let plugins = self.plugins.clone();
            if let Some(h) = &mut self.host {
                let ended = h.reap(&plugins, node.as_deref());
                if !ended.is_empty() {
                    self.status_dirty = true;
                }
            }
            if self.status_dirty {
                self.status_dirty = false;
                if let Some(h) = &self.host {
                    host::write_status(
                        &super::status_path(&self.config),
                        h,
                        &self.plugins,
                        self.node.as_ref(),
                    );
                }
            }
        }
        let incoming = self.host.as_ref().map(Host::poll).unwrap_or_default();
        for m in incoming {
            redraw.extend(self.receive(m));
        }
        let now = Instant::now();
        for p in &self.placed {
            if let (Some(place), Some(face)) = (p.place, self.faces.get_mut(&p.id))
                && face
                    .flash
                    .is_some_and(|(_, t)| now.duration_since(t) >= FLASH)
            {
                face.flash = None;
                redraw.push(place);
            }
        }
        redraw.sort_by_key(|p| format!("{p:?}"));
        redraw.dedup();
        redraw
    }

    /// Install and remove what the settings window queued, then notice plugins added,
    /// changed or removed by hand.
    fn scan(&mut self) -> Vec<Place> {
        let dir = super::dir(&self.config);
        self.install_queued();
        if self.node_arrived() {
            // Look again at every plugin, so those that were waiting start.
            self.seen.clear();
        }
        let listing = listing(&dir);
        if listing == self.seen {
            return Vec::new();
        }
        self.seen = listing;
        let (plugins, bad) = manifest::installed(&dir);
        for (d, why) in bad {
            log!("plugins: {}: {why}", d.display());
        }
        let wants_node = plugins
            .iter()
            .any(|p| matches!(p.launch(), Launch::Node(_)));
        if wants_node {
            self.node = install::find_node();
        }
        let node = self.node.as_ref().map(|(p, _)| p.clone());
        let host = self.host.as_mut().expect("checked by tick");
        // Stop plugins removed or changed; start new and changed ones.
        for old in &self.plugins {
            let still = plugins
                .iter()
                .any(|p| p.uuid == old.uuid && p.manifest.version == old.manifest.version);
            if !still {
                host.stop(&old.uuid);
                self.conns.remove(&old.uuid);
            }
        }
        for p in &plugins {
            if !host.running(&p.uuid) && !host.problems.contains_key(&p.uuid) {
                host.launch(p, node.as_deref());
            } else if host.problems.contains_key(&p.uuid) && node.is_some() {
                // Node.js may have arrived since.
                if let Launch::Node(_) = p.launch() {
                    host.launch(p, node.as_deref());
                }
            }
        }
        self.plugins = plugins;
        self.pictures.borrow_mut().clear();
        for p in &mut self.placed {
            p.plugin = self
                .plugins
                .iter()
                .find(|pl| pl.action(&p.action).is_some())
                .map(|pl| pl.uuid.clone());
        }
        self.status_dirty = true;
        self.placed.iter().filter_map(|p| p.place).collect()
    }

    /// Whether Node.js has turned up for a plugin waiting for it: fetched from the settings
    /// window (noticed at once), or installed in Windows (looked for every few seconds).
    fn node_arrived(&mut self) -> bool {
        if self.node.is_some()
            || !self
                .plugins
                .iter()
                .any(|p| matches!(p.launch(), Launch::Node(_)))
        {
            return false;
        }
        // Our own copy is checked soon after it appears; one that doesn't start isn't tried
        // more often than any other.
        let fetched = install::own_node().is_some_and(|p| p.is_file());
        let every = if fetched {
            SCAN_EVERY * 2
        } else {
            NODE_LOOK_EVERY
        };
        if self.last_node_look.is_some_and(|t| t.elapsed() < every) {
            return false;
        }
        self.last_node_look = Some(Instant::now());
        self.node = install::find_node();
        if let Some((path, version)) = &self.node {
            log!("plugins: using Node.js {version} ({})", path.display());
        }
        self.node.is_some()
    }

    fn install_queued(&mut self) {
        let incoming = super::incoming_dir(&self.config);
        let removing = super::removing_dir(&self.config);
        let plugins_dir = super::dir(&self.config);
        for f in files(&removing) {
            let uuid = f
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_owned();
            if let Some(p) = self.plugins.iter().find(|p| p.uuid == uuid) {
                if let Some(h) = &mut self.host {
                    h.stop(&uuid);
                }
                match std::fs::remove_dir_all(&p.dir) {
                    Ok(()) => log!("plugins: removed {uuid}"),
                    Err(e) => log!("plugins: removing {uuid}: {e}"),
                }
            }
            let _ = std::fs::remove_file(&f);
        }
        for f in files(&incoming) {
            match Package::open(&f) {
                Ok(pkg) => {
                    let folder = pkg.folder.clone();
                    if let Some(old) = self.plugins.iter().find(|p| {
                        p.dir
                            .file_name()
                            .is_some_and(|n| n.to_string_lossy() == folder)
                    }) && let Some(h) = &mut self.host
                    {
                        h.stop(&old.uuid);
                    }
                    // Give a stopped plugin a moment to let go of its files.
                    let mut result = pkg.install(&plugins_dir);
                    for _ in 0..10 {
                        if result.is_ok() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(200));
                        result = pkg.install(&plugins_dir);
                    }
                    match result {
                        Ok(d) => log!(
                            "plugins: installed {} {} in {}",
                            pkg.manifest.name,
                            pkg.manifest.version,
                            d.display()
                        ),
                        Err(e) => log!("plugins: installing {}: {e:#}", f.display()),
                    }
                }
                Err(e) => log!("plugins: {}: {e:#}", f.display()),
            }
            let _ = std::fs::remove_file(&f);
        }
    }

    fn send(&self, uuid: &str, msg: &Json) {
        if let (Some(h), Some(conn)) = (&self.host, self.conns.get(uuid)) {
            h.send(*conn, msg);
        }
    }

    fn settings_payload(&self, p: &Placed) -> Json {
        let face = self.faces.get(&p.id);
        let mut payload = json!({
            "settings": self.store.get("actions", &p.id),
            "resources": self.store.get("resources", &p.id),
            "coordinates": p.place.map_or(json!({"column": 0, "row": 0}), Place::coordinates),
            "controller": p.place.map_or_else(
                || if self.def(&p.action).is_some_and(|(_, a)| !a.on_keys()) { "Encoder" } else { "Keypad" },
                Place::controller,
            ),
            "isInMultiAction": false,
        });
        if let Some((_, a)) = self.def(&p.action)
            && a.state_count() > 1
        {
            payload["state"] = face.map_or(0, |f| f.state).into();
        }
        payload
    }

    fn send_ev(&self, event: &str, p: &Placed) {
        self.send_with(event, p, |_| {});
    }

    /// Send `event` about `p`, with its usual payload, after `extra` has changed the message.
    fn send_with(&self, event: &str, p: &Placed, extra: impl FnOnce(&mut Json)) {
        let Some(uuid) = &p.plugin else {
            return;
        };
        let mut msg = json!({
            "event": event,
            "action": p.action,
            "context": p.id,
            "device": DEVICE_ID,
            "payload": self.settings_payload(p),
        });
        extra(&mut msg);
        self.send(uuid, &msg);
    }

    fn placed_at(&self, place: Place) -> Option<Placed> {
        self.placed.iter().find(|p| p.place == Some(place)).cloned()
    }

    fn placed_id(&self, id: &str) -> Option<Placed> {
        self.placed.iter().find(|p| p.id == id).cloned()
    }

    /// A key, the dial or a knob went down or up.
    pub fn press(&mut self, place: Place, down: bool) -> Vec<Place> {
        let Some(p) = self.placed_at(place) else {
            return Vec::new();
        };
        if let Place::Key(_) = place {
            if down {
                self.send_ev("keyDown", &p);
                return Vec::new();
            }
            // Two-state actions turn over by themselves on release, as on a Stream Deck.
            let mut redraw = Vec::new();
            if let Some((_, a)) = self.def(&p.action)
                && a.state_count() == 2
                && !a.disable_automatic_states
                && let Some(face) = self.faces.get_mut(&p.id)
            {
                face.state = 1 - face.state.min(1);
                redraw.push(place);
            }
            self.send_ev("keyUp", &p);
            return redraw;
        }
        if down {
            self.pressed.insert(place);
            self.send_ev("dialDown", &p);
        } else {
            self.pressed.remove(&place);
            self.send_ev("dialUp", &p);
        }
        Vec::new()
    }

    /// The dial or a knob turned by `ticks` (positive clockwise).
    pub fn turn(&mut self, place: Place, ticks: i32) {
        if let Some(p) = self.placed_at(place) {
            let pressed = self.pressed.contains(&place);
            self.send_with("dialRotate", &p, |m| {
                m["payload"]["ticks"] = ticks.into();
                m["payload"]["pressed"] = pressed.into();
            });
        }
    }

    fn receive(&mut self, m: Incoming) -> Vec<Place> {
        match m {
            Incoming::Open(conn, Who::Plugin(uuid)) => {
                log!("plugin {uuid}: connected");
                self.conns.insert(uuid.clone(), conn);
                self.send(
                    &uuid,
                    &json!({
                        "event": "deviceDidConnect",
                        "device": DEVICE_ID,
                        "deviceInfo": host::device(),
                    }),
                );
                let mine: Vec<Placed> = self
                    .placed
                    .iter()
                    .filter(|p| p.plugin.as_deref() == Some(&uuid))
                    .cloned()
                    .collect();
                for p in &mine {
                    self.send_ev("willAppear", p);
                }
                for id in self.ghosts.clone() {
                    if let Some(p) = self.ghost(&id)
                        && p.plugin.as_deref() == Some(&uuid)
                    {
                        self.send_ev("willAppear", &p);
                    }
                }
                Vec::new()
            }
            Incoming::Closed(conn, Who::Plugin(uuid)) => {
                if self.conns.get(&uuid) == Some(&conn) {
                    self.conns.remove(&uuid);
                    log!("plugin {uuid}: disconnected");
                }
                Vec::new()
            }
            Incoming::Open(conn, Who::Inspector { id, action }) => {
                let secret = self
                    .host
                    .as_ref()
                    .map(|h| h.secret.clone())
                    .unwrap_or_default();
                let pi = format!("pi:{secret}:{id}:{action}");
                self.inspectors.insert(id.clone(), (conn, pi));
                let p = match self.placed_id(&id) {
                    Some(p) => p,
                    None => {
                        // Not on show: appear just for the settings page.
                        self.ghosts.insert(id.clone());
                        self.faces.entry(id.clone()).or_default();
                        let p = Placed {
                            place: None,
                            action: action.clone(),
                            id: id.clone(),
                            plugin: self.plugin_of(&action).map(|pl| pl.uuid.clone()),
                        };
                        self.send_ev("willAppear", &p);
                        p
                    }
                };
                if let Some(uuid) = &p.plugin {
                    self.send(
                        uuid,
                        &json!({
                            "event": "propertyInspectorDidAppear",
                            "action": p.action, "context": p.id, "device": DEVICE_ID,
                        }),
                    );
                }
                Vec::new()
            }
            Incoming::Closed(conn, Who::Inspector { id, action }) => {
                if self.inspectors.get(&id).is_some_and(|(c, _)| *c == conn) {
                    self.inspectors.remove(&id);
                }
                let p = self.placed_id(&id).or_else(|| self.ghost(&id));
                if let Some(p) = p
                    && let Some(uuid) = &p.plugin
                {
                    self.send(
                        uuid,
                        &json!({
                            "event": "propertyInspectorDidDisappear",
                            "action": action, "context": id, "device": DEVICE_ID,
                        }),
                    );
                    if self.ghosts.remove(&id) && self.placed_id(&id).is_none() {
                        self.send_ev("willDisappear", &p);
                        self.faces.remove(&id);
                    }
                }
                Vec::new()
            }
            Incoming::Message(Who::Plugin(uuid), msg) => self.on_plugin_message(&uuid, &msg),
            Incoming::Message(Who::Inspector { id, action }, msg) => {
                self.on_inspector_message(&id, &action, &msg);
                Vec::new()
            }
        }
    }

    fn ghost(&self, id: &str) -> Option<Placed> {
        if !self.ghosts.contains(id) {
            return None;
        }
        let action = self
            .inspectors
            .get(id)
            .and_then(|(_, pi)| pi.splitn(4, ':').nth(3))
            .unwrap_or("")
            .to_owned();
        Some(Placed {
            place: None,
            plugin: self.plugin_of(&action).map(|pl| pl.uuid.clone()),
            action,
            id: id.to_owned(),
        })
    }

    fn to_inspector(&self, id: &str, event: &str, action: &str, payload: Json) {
        if let (Some(h), Some((conn, pi))) = (&self.host, self.inspectors.get(id)) {
            h.send(
                *conn,
                &json!({
                    "event": event, "action": action, "context": pi, "device": DEVICE_ID,
                    "payload": payload,
                }),
            );
        }
    }

    fn on_plugin_message(&mut self, uuid: &str, msg: &Json) -> Vec<Place> {
        let event = msg["event"].as_str().unwrap_or("");
        let context = msg["context"].as_str().unwrap_or("").to_owned();
        let payload = &msg["payload"];
        let target = self
            .placed_id(&context)
            .or_else(|| self.ghost(&context))
            .filter(|p| p.plugin.as_deref() == Some(uuid));
        let place = target.as_ref().and_then(|p| p.place);
        // Only the plugin's own controls: another plugin's are left alone.
        let mine = target.is_some();
        let redraw = |faces: &mut HashMap<String, Face>, f: &dyn Fn(&mut Face)| {
            if !mine {
                return Vec::new();
            }
            if let Some(face) = faces.get_mut(&context) {
                f(face);
                return place.into_iter().collect();
            }
            Vec::new()
        };
        match event {
            "setSettings" => {
                if let Some(p) = &target {
                    self.store.set("actions", &context, payload.clone());
                    let mut pl = self.settings_payload(p);
                    pl["settings"] = payload.clone();
                    self.to_inspector(&context, "didReceiveSettings", &p.action, pl);
                }
                Vec::new()
            }
            "getSettings" => {
                if let Some(p) = &target {
                    // Stream Deck 7.1 answers a request with its id, so the plugin can tell
                    // the answer from a change made in the settings page.
                    self.send_with("didReceiveSettings", p, |m| {
                        if !msg["id"].is_null() {
                            m["id"] = msg["id"].clone();
                        }
                    });
                }
                Vec::new()
            }
            "setResources" => {
                if target.is_some() {
                    self.store.set("resources", &context, payload.clone());
                }
                Vec::new()
            }
            "getResources" => {
                if let Some(p) = &target {
                    let resources = self.store.get("resources", &p.id);
                    self.send_with("didReceiveResources", p, |m| {
                        m["payload"] = json!({ "resources": resources });
                        if !msg["id"].is_null() {
                            m["id"] = msg["id"].clone();
                        }
                    });
                }
                Vec::new()
            }
            "setGlobalSettings" => {
                self.store.set("global", uuid, payload.clone());
                let ids: Vec<(String, String)> = self
                    .inspectors
                    .iter()
                    .filter_map(|(id, (_, pi))| {
                        let action = pi.splitn(4, ':').nth(3)?.to_owned();
                        (self.plugin_of(&action).map(|p| p.uuid.as_str()) == Some(uuid))
                            .then(|| (id.clone(), action))
                    })
                    .collect();
                for (id, action) in ids {
                    self.to_inspector(
                        &id,
                        "didReceiveGlobalSettings",
                        &action,
                        json!({ "settings": payload }),
                    );
                }
                Vec::new()
            }
            "getGlobalSettings" => {
                let mut m = json!({
                    "event": "didReceiveGlobalSettings",
                    "payload": { "settings": self.store.get("global", uuid) },
                });
                if !msg["id"].is_null() {
                    m["id"] = msg["id"].clone();
                }
                self.send(uuid, &m);
                Vec::new()
            }
            "openUrl" => {
                open_url(payload["url"].as_str().unwrap_or(""));
                Vec::new()
            }
            "logMessage" => {
                let now = Instant::now();
                let (since, n) = self.logged.entry(uuid.to_owned()).or_insert((now, 0));
                if now.duration_since(*since) >= Duration::from_secs(60) {
                    (*since, *n) = (now, 0);
                }
                *n += 1;
                if *n > LOG_PER_MINUTE {
                    if *n == LOG_PER_MINUTE + 1 {
                        log!("plugin {uuid}: more messages this minute are left out");
                    }
                    return Vec::new();
                }
                let text: String = payload["message"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(500)
                    .collect();
                log!("plugin {uuid}: {text}");
                Vec::new()
            }
            "setTitle" => {
                let title = payload["title"].as_str().map(str::to_owned);
                let state = payload["state"].as_u64().map(|s| s as usize);
                let states = self.states_of(&target);
                redraw(&mut self.faces, &|f| {
                    for s in state.map_or(0..states, |s| s..s + 1) {
                        match &title {
                            Some(t) => f.titles.insert(s, t.clone()),
                            None => f.titles.remove(&s),
                        };
                    }
                })
            }
            "setImage" => {
                let image = payload["image"]
                    .as_str()
                    .map(str::to_owned)
                    .filter(|s| !s.is_empty());
                let state = payload["state"].as_u64().map(|s| s as usize);
                let states = self.states_of(&target);
                redraw(&mut self.faces, &|f| {
                    for s in state.map_or(0..states, |s| s..s + 1) {
                        match &image {
                            Some(i) => f.images.insert(s, i.clone()),
                            None => f.images.remove(&s),
                        };
                    }
                })
            }
            "setState" => {
                let s = payload["state"].as_u64().unwrap_or(0) as usize;
                let states = self.states_of(&target);
                redraw(&mut self.faces, &|f| {
                    f.state = s.min(states.saturating_sub(1))
                })
            }
            "showOk" | "showAlert" => {
                let flash = if event == "showOk" {
                    Flash::Ok
                } else {
                    Flash::Alert
                };
                redraw(&mut self.faces, &|f| {
                    f.flash = Some((flash, Instant::now()))
                })
            }
            "setFeedback" => {
                let Json::Object(o) = payload else {
                    return Vec::new();
                };
                redraw(&mut self.faces, &|f| f.feedback.extend(o.clone()))
            }
            "setFeedbackLayout" => {
                let dir = self
                    .plugins
                    .iter()
                    .find(|p| p.uuid == uuid)
                    .map(|p| p.dir.clone());
                let items = payload["layout"]
                    .as_str()
                    .and_then(|l| layout(l, dir.as_deref()));
                redraw(&mut self.faces, &|f| f.layout = items.clone())
            }
            "sendToPropertyInspector" => {
                if let Some(p) = &target {
                    self.to_inspector(
                        &context,
                        "sendToPropertyInspector",
                        &p.action,
                        payload.clone(),
                    );
                }
                Vec::new()
            }
            // Profiles bundled with plugins, trigger descriptions and resources aren't used.
            _ => Vec::new(),
        }
    }

    fn states_of(&self, p: &Option<Placed>) -> usize {
        p.as_ref()
            .and_then(|p| self.def(&p.action))
            .map_or(1, |(_, a)| a.state_count())
    }

    fn on_inspector_message(&mut self, id: &str, action: &str, msg: &Json) {
        let event = msg["event"].as_str().unwrap_or("");
        let payload = &msg["payload"];
        let Some(p) = self.placed_id(id).or_else(|| self.ghost(id)) else {
            return;
        };
        let Some(uuid) = p.plugin.clone() else {
            return;
        };
        match event {
            "setSettings" => {
                self.store.set("actions", id, payload.clone());
                self.send_ev("didReceiveSettings", &p);
            }
            "getSettings" => {
                let pl = self.settings_payload(&p);
                self.to_inspector(id, "didReceiveSettings", action, pl);
            }
            "setGlobalSettings" => {
                self.store.set("global", &uuid, payload.clone());
                self.send(
                    &uuid,
                    &json!({ "event": "didReceiveGlobalSettings", "payload": { "settings": payload } }),
                );
            }
            "getGlobalSettings" => {
                let settings = self.store.get("global", &uuid);
                self.to_inspector(
                    id,
                    "didReceiveGlobalSettings",
                    action,
                    json!({ "settings": settings }),
                );
            }
            "sendToPlugin" => self.send(
                &uuid,
                &json!({
                    "event": "sendToPlugin", "action": action, "context": id, "payload": payload,
                }),
            ),
            "openUrl" => open_url(payload["url"].as_str().unwrap_or("")),
            "logMessage" => log!(
                "plugin {uuid} settings: {}",
                payload["message"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(500)
                    .collect::<String>()
            ),
            _ => {}
        }
    }

    /// A picture from a plugin's files or a data URL, decoded once per size.
    fn picture(&self, plugin: &Plugin, src: &str, size: u32) -> Option<Arc<RgbaImage>> {
        let key = (plugin.uuid.clone(), src.to_owned(), size);
        if let Some(hit) = self.pictures.borrow().get(&key) {
            return hit.clone();
        }
        let img = draw::picture(src, &plugin.dir, size, size).map(Arc::new);
        let mut cache = self.pictures.borrow_mut();
        if cache.len() > 256 {
            cache.clear();
        }
        cache.insert(key, img.clone());
        img
    }

    /// The face of the plugin action on `key`, if one is there.
    pub fn key_face(&self, r: &Renderer, size: (u32, u32), key: u8) -> Option<RgbImage> {
        let p = self.placed_at(Place::Key(key))?;
        let Some((plugin, a)) = self.def(&p.action) else {
            return Some(draw::key(
                r,
                size,
                &KeyLook {
                    image: None,
                    title: Some(if self.plugins.is_empty() {
                        "Plugin\nmissing"
                    } else {
                        "Action\nmissing"
                    }),
                    align: Align::Middle,
                    font_px: 13.0,
                    color: Color([150, 154, 162]),
                    flash: None,
                },
            ));
        };
        let face = self.faces.get(&p.id);
        let state = face.map_or(0, |f| f.state);
        let st = a.state(state);
        let image = match face.and_then(|f| f.images.get(&state)) {
            Some(src) => self.picture(plugin, src, size.0),
            None => st
                .image
                .as_deref()
                .or(a.icon.as_deref())
                .and_then(|src| self.picture(plugin, src, size.0)),
        };
        let title = face
            .and_then(|f| f.titles.get(&state).cloned())
            .or(st.title.clone())
            .filter(|_| st.show_title != Some(false));
        let font_px = st
            .font_size
            .as_ref()
            .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()))
            .unwrap_or(12.0) as f32
            * 1.2;
        Some(draw::key(
            r,
            size,
            &KeyLook {
                image: image.as_deref(),
                title: title.as_deref(),
                align: Align::parse(st.title_alignment.as_deref()),
                font_px,
                color: st
                    .title_color
                    .as_deref()
                    .and_then(draw::color)
                    .unwrap_or(Color([255, 255, 255])),
                flash: face.and_then(|f| f.flash.map(|(k, _)| k)),
            },
        ))
    }

    /// The dial's screen when a plugin action is on the dial.
    pub fn dial_screen(&self, r: &Renderer, size: (u32, u32)) -> Option<RgbImage> {
        let p = self.placed_at(Place::Dial)?;
        let (plugin, a) = self.def(&p.action)?;
        let face = self.faces.get(&p.id);
        let enc = a.encoder.clone().unwrap_or_default();
        let items = face
            .and_then(|f| f.layout.clone())
            .or_else(|| layout(enc.layout.as_deref().unwrap_or("$X1"), Some(&plugin.dir)))
            .unwrap_or_else(|| draw::builtin_layout("$X1").unwrap_or_default());
        let mut fb = Map::new();
        fb.insert("title".into(), a.name.clone().into());
        let icon = face
            .and_then(|f| f.images.get(&f.state).cloned())
            .or(enc.icon.clone())
            .or(a.icon.clone());
        if let Some(icon) = icon {
            fb.insert("icon".into(), icon.into());
        }
        if let Some(f) = face {
            if let Some(t) = f.titles.get(&f.state) {
                fb.insert("title".into(), t.clone().into());
            }
            fb.extend(f.feedback.clone());
        }
        let mut img = draw::dial(r, size, &items, &fb, &plugin.dir);
        if face.and_then(|f| f.flash).is_some() {
            for px in img.pixels_mut() {
                px.0 = px.0.map(|c| (c as u16 * 2 / 5) as u8);
            }
        }
        Some(img)
    }
}

/// A built-in layout id, or a layout file in the plugin's folder.
fn layout(id: &str, dir: Option<&Path>) -> Option<Vec<Json>> {
    if let Some(items) = draw::builtin_layout(id) {
        return Some(items);
    }
    let file = manifest::inside(dir?, id)?;
    let j: Json = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    j["items"].as_array().cloned()
}

/// Folders and manifest times under `dir`, to notice changes.
fn listing(dir: &Path) -> Vec<(PathBuf, Option<SystemTime>)> {
    let mut v: Vec<(PathBuf, Option<SystemTime>)> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("sdPlugin"))
                })
                .map(|p| {
                    let t = std::fs::metadata(p.join("manifest.json"))
                        .and_then(|m| m.modified())
                        .ok();
                    (p, t)
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn files(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file())
                .collect()
        })
        .unwrap_or_default()
}

/// Open a web address in the default browser (http and https only).
fn open_url(url: &str) {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        log!("plugins: not opening {url:?}: only web addresses");
        return;
    }
    crate::desktop::open(url);
}
