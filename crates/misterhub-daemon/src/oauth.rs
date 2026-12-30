//! Signing in to a service on the web (Twitch, Discord) as a public client: with the app's id
//! alone, no app password. What signing in gives is kept in [`crate::secrets`]; it runs out
//! after hours or days and is then swapped for a new one, each being good for one swap only.

use std::time::Duration;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use crate::{http, secrets};

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX: usize = 1 << 20;

/// Someone signed in, through the app `client_id`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    pub client_id: String,
    pub access: String,
    pub refresh: String,
    /// Their id with the service, and the name to show.
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub name: String,
}

impl Login {
    /// From a service's answer to a token request.
    pub fn from_answer(client_id: &str, answer: &Json) -> anyhow::Result<Self> {
        let part = |k: &str| {
            answer[k]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .with_context(|| format!("the answer has no {k}"))
        };
        Ok(Self {
            client_id: client_id.to_owned(),
            access: part("access_token")?,
            refresh: part("refresh_token")?,
            user: String::new(),
            name: String::new(),
        })
    }
}

/// Where a login is kept.
pub enum Store {
    /// In [`crate::secrets`], under this name.
    Secret(&'static str),
    #[cfg(test)]
    Memory(std::sync::Mutex<Option<Login>>),
}

impl Store {
    /// The login made through `client_id`: one made through another app is no use to it.
    pub fn get(&self, client_id: &str) -> Option<Login> {
        let login: Login = match self {
            Store::Secret(name) => serde_json::from_str(&secrets::get(name)?).ok()?,
            #[cfg(test)]
            Store::Memory(m) => m.lock().unwrap().clone()?,
        };
        (login.client_id == client_id).then_some(login)
    }

    pub fn set(&self, login: Option<&Login>) -> anyhow::Result<()> {
        match self {
            Store::Secret(name) => {
                let text = login.map(serde_json::to_string).transpose()?;
                secrets::set(name, text.as_deref())
            }
            #[cfg(test)]
            Store::Memory(m) => {
                *m.lock().unwrap() = login.cloned();
                Ok(())
            }
        }
    }

    /// Forget the login, once nobody is swapping it: the new one would be kept after all.
    pub fn forget(&self) -> anyhow::Result<()> {
        let _held = self.hold();
        self.set(None)
    }

    /// Held while a login is swapped, so the Settings window and the tray program don't both
    /// use up the one swap it's good for.
    fn hold(&self) -> Option<std::fs::File> {
        match self {
            Store::Secret(name) => crate::dirs::hold(&format!("{name}.lock")),
            #[cfg(test)]
            Store::Memory(_) => None,
        }
    }
}

/// `pairs` as a web form.
pub fn form(pairs: &[(&str, &str)]) -> String {
    let escaped = |s: &str| {
        s.bytes().fold(String::new(), |mut out, b| {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                    out.push(b as char);
                }
                _ => out.push_str(&format!("%{b:02X}")),
            }
            out
        })
    };
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", escaped(k), escaped(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Send `pairs` to `url` as a form, and return the answer's status and its JSON.
pub fn post_form(url: &str, pairs: &[(&str, &str)]) -> anyhow::Result<(u32, Json)> {
    let (status, body) = http::request(
        "POST",
        url,
        &[("Content-Type", "application/x-www-form-urlencoded")],
        Some(form(pairs).as_bytes()),
        TIMEOUT,
        MAX,
    )?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(Json::Null)))
}

/// What a service gives as the reason it said no.
pub fn reason(status: u32, answer: &Json) -> String {
    ["error_description", "message", "error"]
        .iter()
        .find_map(|k| answer[*k].as_str().filter(|s| !s.is_empty()))
        .map_or_else(|| format!("it answered {status}"), str::to_owned)
}

/// Swap `old`, which the service no longer takes, for a new login at `url`, and keep that. One
/// that can't be swapped is forgotten: only signing in again helps then.
pub fn renew(store: &Store, url: &str, old: &Login) -> anyhow::Result<Login> {
    let _held = store.hold();
    // Someone else may have been first, or signed out.
    let now = store
        .get(&old.client_id)
        .context("sign in again in Settings › Connections")?;
    if now.access != old.access {
        return Ok(now);
    }
    let (status, answer) = post_form(
        url,
        &[
            ("client_id", &old.client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", &old.refresh),
        ],
    )?;
    match status {
        200 => {}
        400 | 401 => {
            store.set(None)?;
            bail!(
                "the sign-in has run out ({}): sign in again in Settings › Connections",
                reason(status, &answer)
            );
        }
        _ => bail!("renewing the sign-in: {}", reason(status, &answer)),
    }
    let mut new = Login::from_answer(&old.client_id, &answer)?;
    new.user.clone_from(&old.user);
    new.name.clone_from(&old.name);
    store.set(Some(&new))?;
    Ok(new)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A web server that answers with what `answer` says to each request, given as
    /// `METHOD /path body` and its Authorization header. Returns its address and the requests.
    pub fn server(
        answer: impl Fn(&str, &str) -> (u16, Json) + Send + 'static,
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let http = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let at = format!("http://{}", http.server_addr().to_ip().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        std::thread::spawn(move || {
            for mut r in http.incoming_requests() {
                let mut body = String::new();
                r.as_reader().read_to_string(&mut body).unwrap();
                let auth = r
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Authorization"))
                    .map_or(String::new(), |h| h.value.to_string());
                let line = format!("{} {} {body}", r.method(), r.url());
                let line = line.trim().to_owned();
                let (status, json) = answer(&line, &auth);
                seen.lock().unwrap().push(line);
                let text = if json.is_null() {
                    String::new()
                } else {
                    json.to_string()
                };
                let _ = r.respond(tiny_http::Response::from_string(text).with_status_code(status));
            }
        });
        (at, asked)
    }

    pub fn login(access: &str) -> Login {
        Login {
            client_id: "app".into(),
            access: access.into(),
            refresh: format!("{access}-next"),
            user: "42".into(),
            name: "Sam".into(),
        }
    }

    #[test]
    fn forms_are_escaped() {
        assert_eq!(
            form(&[("a b", "c&d=é"), ("x", "1-2_3.~")]),
            "a%20b=c%26d%3D%C3%A9&x=1-2_3.~"
        );
    }

    #[test]
    fn a_login_is_swapped_once_and_forgotten_when_it_cannot_be() {
        let (at, asked) = server(|line, _| {
            if line.contains("one-next") {
                let new = serde_json::json!({ "access_token": "two", "refresh_token": "two-next" });
                (200, new)
            } else {
                (
                    400,
                    serde_json::json!({ "message": "Invalid refresh token" }),
                )
            }
        });
        let store = Store::Memory(Mutex::new(Some(login("one"))));
        assert!(store.get("another app").is_none());
        let new = renew(&store, &at, &login("one")).unwrap();
        assert_eq!((new.access.as_str(), new.name.as_str()), ("two", "Sam"));
        assert!(store.get("app") == Some(new));
        // Whoever still has the old one gets the new one, without another swap.
        assert_eq!(renew(&store, &at, &login("one")).unwrap().access, "two");
        assert_eq!(asked.lock().unwrap().len(), 1);
        let e = renew(&store, &at, &login("two")).err().unwrap().to_string();
        assert!(
            e.contains("Invalid refresh token") && e.contains("sign in again"),
            "{e}"
        );
        assert!(store.get("app").is_none());
    }
}
