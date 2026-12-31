//! `MisterHUB --mcp`: an MCP server on stdin/stdout for AI assistants (Claude Desktop, Claude
//! Code and others), which passes each tool call to the running MisterHUB's local API.
//!
//! It holds no hub of its own: MisterHUB must be running with the API turned on. The port and
//! token come from `api.json` beside the config, read on every call so a restart is picked up.

use std::io::{BufRead, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value as Json, json};

/// Protocol versions this server speaks, newest first.
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "MisterHUB drives a Cooler Master MasterHUB: a 15-key LCD keypad \
(keys 0 to 14, row by row from the top left, 5 to a row), a dial with a round screen, three \
knobs (left, middle, right), scroll wheels and an LED base. Profiles bind each control to \
actions; one profile is active at a time and can follow the app in front. Use get_status \
first. Actions are written as in the config, e.g. {\"keys\": \"ctrl+shift+m\"}, {\"text\": \
\"hello\"}, {\"media\": \"play_pause\"} (play_pause, next, previous, stop, mute, volume_up, \
volume_down), {\"volume\": 5}, {\"app_volume\": -5}, {\"app_volume\": {\"app\": \"spotify\", \
\"step\": 5}}, {\"app_volume\": \"mute\"} (mutes or unmutes the app in front; a named one with \
\"step\": \"mute\"), {\"mic\": 5}, {\"mic\": \"mute\"} (turns the microphone off or on), \
{\"output\": \"headphones\"} or {\"output\": \"next\"} (the default playback device; \"input\" \
for recording), {\"brightness\": 10} or {\"brightness\": {\"monitor\": 2, \"step\": 10}} \
(monitor brightness over DDC/CI), {\"hub_brightness\": -10} (the hub's screens), {\"game_keys\": \"shift+f5\"} (scan codes, for \
games), {\"seek\": 10} (seconds, in what's playing), \
{\"monitor_input\": {\"monitor\": 1, \"input\": \"hdmi1\"}} (dp1, dp2, hdmi1, hdmi2, usbc; a list goes \
round them), {\"stopwatch\": \"start\"} (or pause; \"reset\"), {\"pin\": \"toggle\"} (the hub stays on its \
profile; \"on\", \"off\"), {\"hold_keys\": \"f13\"} (down as long as the control is; only in a binding), \
{\"scroll\": 3}, {\"run\": \"notepad.exe\"} or {\"run\": [\"program\", \"arg\"]}, \
{\"profile\": \"name\"}, {\"macro\": [{\"keys\": \"ctrl+a\"}, {\"wait\": 100}, {\"keys\": \
\"ctrl+c\"}]}, {\"by_app\": {\"spotify\": {\"keys\": \"alt+shift+b\"}, \"*\": {\"media\": \
\"next\"}}} (by the app in front; \"*\" is any other), {\"lights\": \"toggle\"} (the switch over every profile's LEDs: \"on\", \"dim\", \"off\", \"toggle\" or \"cycle\"; profiles keep their own lighting), {\"close\": \"spotify\"} (closes that app's \
windows, or \"app_in_front\"; {\"close\": {\"app\": \"spotify\", \"force\": true}} loses unsaved \
work), {\"sound\": \"C:/sounds/ding.mp3\"}, {\"sound\": {\"folder\": \"C:/sounds\", \"volume\": 50}} \
(a random one) or {\"sound\": \"stop\"}, {\"lighting\": {\"effect\": \"breathing\", \"color\": \
\"#FF0000\"}} (over the profile's, until the same again, {\"lighting\": \"profile\"} or another \
profile), {\"obs\": \"record\"}, {\"streamlabs\": \"record\"}, {\"twitch\": \"clip\"} and \
{\"discord\": \"mute\"} (when set up under Connections), {\"page\": \"next\"}, \"previous\" or a \
number from 1. A profile has \"keys\", or up to 10 \"pages\" each with its own \"keys\" (and \
an optional \"name\"); knobs, wheels and the dial are the same on every page. A profile with \
\"base\": \"Base\" takes whatever it leaves out from that profile (page by page); get_config \
shows profiles as written. To change bindings, read get_config, change it and send the whole of it back \
with set_config (a key with \"confirm\": true asks for a second press); the hub follows at once. Ask the user before set_config, run_action with run, twitch, \
close, keys or text, or anything else they didn't ask for.";

fn tools() -> Json {
    let control = json!({
        "type": "string",
        "description": "key:0 to key:14 (row by row from the top left), dial, knob:left, knob:middle or knob:right",
    });
    json!([
        {
            "name": "get_status",
            "description": "The active profile, all profiles, the app in front, whether profiles follow apps, why this profile is showing, what last didn't work, the modules plugged in, messages on keys and any problem with the config.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "switch_profile",
            "description": "Make a profile active, as picking it from the tray does.",
            "inputSchema": {
                "type": "object",
                "properties": { "name": { "type": "string", "description": "The profile's name" } },
                "required": ["name"],
            },
        },
        {
            "name": "follow_apps",
            "description": "Turn on or off profiles that switch with the app in front.",
            "inputSchema": {
                "type": "object",
                "properties": { "on": { "type": "boolean" } },
                "required": ["on"],
            },
        },
        {
            "name": "press",
            "description": "Do what a key, the dial or a knob is set to do in the active profile, as if pressed.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "control": control,
                    "how": { "type": "string", "enum": ["press", "hold", "double"], "description": "Default press" },
                },
                "required": ["control"],
            },
        },
        {
            "name": "run_action",
            "description": "Run one action, written as in the config (see the server instructions), without binding it.",
            "inputSchema": {
                "type": "object",
                "properties": { "action": { "type": "object", "description": "e.g. {\"media\": \"play_pause\"}" } },
                "required": ["action"],
            },
        },
        {
            "name": "stop_macros",
            "description": "Stop every macro that runs or waits for its turn, and let go of the keys it holds down.",
            "inputSchema": { "type": "object", "properties": {} },
        },
        {
            "name": "show_message",
            "description": "Show short text on a key for a while, over what it shows; empty text takes the message down.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "integer", "minimum": 0, "maximum": 14 },
                    "text": { "type": "string", "description": "A few words; \\n breaks the line" },
                    "seconds": { "type": "integer", "minimum": 0, "maximum": 3600, "description": "Default 10; 0 keeps it until taken down" },
                    "color": { "type": "string", "description": "Background, #RRGGBB; default blue" },
                },
                "required": ["key", "text"],
            },
        },
        {
            "name": "get_config",
            "description": "The whole config as JSON (the TOML file's tables and arrays), its path, and any problem with it.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": { "readOnlyHint": true },
        },
        {
            "name": "set_config",
            "description": "Replace the whole config with this one: get_config's config, changed. Anything left out is removed. Refused, unchanged, if it isn't valid; comments are kept where the layout allows. The first change is backed up to config.toml.bak.",
            "inputSchema": {
                "type": "object",
                "properties": { "config": { "type": "object" } },
                "required": ["config"],
            },
            "annotations": { "destructiveHint": true },
        },
    ])
}

/// Serve MCP on stdin/stdout until stdin closes.
pub fn run(config: &Path) -> anyhow::Result<()> {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Json>(&line) {
            Ok(Json::Array(batch)) => {
                let replies: Vec<Json> = batch.iter().filter_map(|m| handle(config, m)).collect();
                (!replies.is_empty()).then_some(Json::Array(replies))
            }
            Ok(msg) => handle(config, &msg),
            Err(e) => Some(json!({
                "jsonrpc": "2.0", "id": null,
                "error": { "code": -32700, "message": format!("parse error: {e}") },
            })),
        };
        if let Some(r) = reply {
            writeln!(out, "{r}")?;
            out.flush()?;
        }
    }
    Ok(())
}

/// The answer to one message, or None for a notification.
fn handle(config: &Path, msg: &Json) -> Option<Json> {
    let id = msg.get("id")?.clone();
    let params = &msg["params"];
    let result = match msg["method"].as_str().unwrap_or("") {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or("");
            let version = VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "misterhub", "title": "MisterHUB", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => Ok(call_tool(
            config,
            params["name"].as_str().unwrap_or(""),
            &params["arguments"],
        )),
        other => Err((-32601, format!("no method {other:?}"))),
    };
    Some(match result {
        Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
        Err((code, message)) => {
            json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
        }
    })
}

/// A tool's result: the API's answer as text, or what went wrong.
fn call_tool(config: &Path, name: &str, args: &Json) -> Json {
    let empty = json!({});
    let args = if args.is_object() { args } else { &empty };
    let pick = |fields: &[&str]| -> Json {
        fields
            .iter()
            .filter(|f| !args[**f].is_null())
            .map(|f| ((*f).to_owned(), args[*f].clone()))
            .collect::<serde_json::Map<_, _>>()
            .into()
    };
    let request = match name {
        "get_status" => Some(("GET", "/api/status", None)),
        "switch_profile" => Some(("POST", "/api/profile", Some(pick(&["name"])))),
        "follow_apps" => Some(("POST", "/api/follow", Some(pick(&["on"])))),
        "press" => Some(("POST", "/api/press", Some(pick(&["control", "how"])))),
        "run_action" => Some(("POST", "/api/action", Some(pick(&["action"])))),
        "stop_macros" => Some(("POST", "/api/stop", Some(json!({})))),
        "show_message" => Some((
            "POST",
            "/api/message",
            Some(pick(&["key", "text", "seconds", "color"])),
        )),
        "get_config" => Some(("GET", "/api/config", None)),
        "set_config" => Some(("PUT", "/api/config", Some(pick(&["config"])))),
        _ => None,
    };
    let outcome = match request {
        Some((method, path, body)) => api_call(config, method, path, body.as_ref()),
        None => Err(format!("no tool {name:?}")),
    };
    match outcome {
        Ok(j) => json!({
            "content": [{ "type": "text", "text": serde_json::to_string_pretty(&j).unwrap_or_default() }],
            "isError": false,
        }),
        Err(e) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
    }
}

const NOT_RUNNING: &str = "MisterHUB isn't running, or its local API is off: in MisterHUB \
Settings > Advanced, turn on \"Let scripts and AI assistants control MisterHUB\" and save.";

/// One request to the local API: its JSON answer, or the error it gave.
pub fn api_call(
    config: &Path,
    method: &str,
    path: &str,
    body: Option<&Json>,
) -> Result<Json, String> {
    let (port, token) = crate::api::read_info(config).map_err(|_| NOT_RUNNING.to_owned())?;
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
        .map_err(|_| NOT_RUNNING.to_owned())?;
    s.set_read_timeout(Some(Duration::from_secs(15)))
        .map_err(|e| e.to_string())?;
    let body = body.map(Json::to_string).unwrap_or_default();
    let io = |e: std::io::Error| format!("talking to MisterHUB: {e}");
    // Whoever listens has to show that it knows the token before it's told it.
    let nonce = crate::api::random_hex(16).map_err(|e| format!("{e:#}"))?;
    let hello = format!(
        "GET {}?nonce={nonce} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n",
        crate::api::HELLO
    );
    s.write_all(hello.as_bytes()).map_err(io)?;
    let proved = read_response(&mut s).is_ok_and(|(status, j)| {
        status == 200
            && j["proof"]
                .as_str()
                .is_some_and(|p| crate::api::same(p, &crate::api::proof(&token, port, &nonce)))
    });
    if !proved {
        return Err(NOT_RUNNING.to_owned());
    }
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes()).map_err(io)?;
    s.write_all(body.as_bytes()).map_err(io)?;
    let (status, answer) = read_response(&mut s)?;
    if (200..300).contains(&status) {
        Ok(answer)
    } else {
        Err(answer["error"]
            .as_str()
            .map_or_else(|| format!("MisterHUB answered {status}"), str::to_owned))
    }
}

/// The most of an answer that's read; past this, it isn't the API.
const ANSWER_MAX: usize = 16 << 20;

/// Status code and JSON body of an HTTP/1.1 response with a Content-Length (as the API sends).
fn read_response(from: &mut impl Read) -> Result<(u16, Json), String> {
    let short = || "MisterHUB's answer was cut short".to_owned();
    let io = |e: std::io::Error| format!("talking to MisterHUB: {e}");
    let mut head = Vec::new();
    let mut one = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 << 10 || from.read(&mut one).map_err(io)? == 0 {
            return Err(short());
        }
        head.push(one[0]);
    }
    let head = String::from_utf8_lossy(&head);
    let length = head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("Content-Length"))
        .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        .filter(|n| *n <= ANSWER_MAX)
        .ok_or_else(short)?;
    let mut body = Vec::new();
    from.take(length as u64)
        .read_to_end(&mut body)
        .map_err(io)?;
    if body.len() < length {
        return Err(short());
    }
    let body = String::from_utf8_lossy(&body);
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("MisterHUB's answer had no status")?;
    let json = if body.trim().is_empty() {
        Json::Null
    } else {
        serde_json::from_str(&body).map_err(|e| format!("MisterHUB's answer isn't JSON: {e}"))?
    };
    Ok((status, json))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_and_tools() {
        let p = Path::new("nowhere/config.toml");
        let init = handle(
            p,
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
        )
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert!(
            handle(
                p,
                &json!({"jsonrpc":"2.0","method":"notifications/initialized"})
            )
            .is_none()
        );
        let list = handle(p, &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).unwrap();
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 9);
        let call = handle(
            p,
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_status","arguments":{}}}),
        )
        .unwrap();
        assert_eq!(call["result"]["isError"], true);
        assert_eq!(call["result"]["content"][0]["text"], NOT_RUNNING);
        let bad = handle(p, &json!({"jsonrpc":"2.0","id":4,"method":"nope"})).unwrap();
        assert_eq!(bad["error"]["code"], -32601);
    }

    #[test]
    fn responses() {
        let read = |mut b: &[u8]| read_response(&mut b);
        let (s, j) =
            read(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 13\r\n\r\n{\"error\":\"x\"}")
                .unwrap();
        assert_eq!((s, j["error"].as_str()), (400, Some("x")));
        assert!(read(b"HTTP/1.1 200 OK").is_err());
        assert!(read(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n{}").is_err());
    }
}
