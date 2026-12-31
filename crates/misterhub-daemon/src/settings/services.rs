//! What the Connections page asks of Streamlabs Desktop, Twitch and Discord. A login is made and
//! asked about here, but never comes back out to the page.

use anyhow::bail;
use serde_json::{Value as Json, json};

use crate::{discord, streamlabs, twitch};

pub type Job = Box<dyn FnOnce() -> anyhow::Result<Json> + Send>;

/// What `cmd` does, when it's one of these: something that may take a while, for a thread of
/// its own.
pub fn job(cmd: &str, args: &Json) -> Option<Job> {
    let app = args["client_id"].as_str().unwrap_or("").trim().to_owned();
    Some(match cmd {
        "streamlabsLists" => Box::new(streamlabs::lists),
        "twitchWho" => Box::new(move || Ok(json!(twitch::signed_in(&app)))),
        // The code to type on Twitch's page, which opens in the browser.
        "twitchSignIn" => Box::new(move || {
            named(&app)?;
            let (code, page) = twitch::begin(&app)?;
            crate::desktop::open(&page);
            Ok(json!({ "code": code, "page": page }))
        }),
        "twitchWait" => Box::new(|| Ok(json!(twitch::finish()?))),
        "twitchSignOut" => Box::new(move || twitch::sign_out(&app).map(|()| Json::Null)),
        "discordWho" => Box::new(move || Ok(json!(discord::signed_in(&app)))),
        "discordSignIn" => Box::new(move || {
            named(&app)?;
            Ok(json!(discord::sign_in(&app)?))
        }),
        "discordSignOut" => Box::new(|| discord::sign_out().map(|()| Json::Null)),
        "discordSounds" => Box::new(move || {
            Ok(discord::sounds(&app)?
                .into_iter()
                .map(|s| {
                    json!({ "id": s.id, "name": s.name, "server": s.server, "server_name": s.server_name })
                })
                .collect())
        }),
        "discordChannels" => Box::new(move || {
            Ok(discord::channels(&app)?
                .into_iter()
                .map(|c| json!({ "id": c.id, "name": c.name, "server": c.server }))
                .collect())
        }),
        _ => return None,
    })
}

fn named(app: &str) -> anyhow::Result<()> {
    if app.is_empty() {
        bail!("enter the app’s ID first");
    }
    Ok(())
}
