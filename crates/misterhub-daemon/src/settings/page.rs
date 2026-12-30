//! Plugins that run as a web page: older Stream Deck plugins whose `CodePath` is an `.html`
//! file. Stream Deck loads the page in a browser it never shows and calls the page's
//! `connectElgatoStreamDeckSocket`; this does the same, in a copy of MisterHUB started by the
//! plugin host (`MisterHUB --plugin-page <plugin folder> <page> -port … -pluginUUID …`).
//!
//! The page sees only its own plugin's files, from an origin of its own, and nothing of
//! MisterHUB but the plugin socket every plugin gets.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde_json::{Value as Json, json};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
#[cfg(windows)]
use wry::WebViewBuilderExtWindows;
use wry::{WebContext, WebViewBuilder};

use super::plugins::{ORIGIN, encode, file_response};
use crate::log;
use crate::plugins::manifest;

/// The first argument that starts a page.
pub const FLAG: &str = "--plugin-page";

#[cfg(windows)]
/// Browser options: wry's own, and a page that's never on screen still runs at full speed (a
/// hidden page's timers would otherwise slow to once a minute). It may also read what any server
/// answers: such plugins talk to speakers, lamps and services that never heard of web pages, and
/// fail without. The page has a browser of its own, so that goes for nothing else, and a plugin
/// that's a program could do it anyway.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,IntensiveWakeUpThrottling \
     --disable-background-timer-throttling --disable-renderer-backgrounding \
     --disable-backgrounding-occluded-windows --autoplay-policy=no-user-gesture-required \
     --disable-web-security";

/// What the plugin host passed.
#[derive(Debug, PartialEq)]
struct Start {
    dir: PathBuf,
    page: PathBuf,
    port: u16,
    uuid: String,
    event: String,
    info: Json,
}

/// Run the page in `args` (everything after [`FLAG`]) until the plugin host stops it.
pub fn run(args: &[OsString]) -> anyhow::Result<()> {
    let s = parse(args)?;
    let rel = s
        .page
        .strip_prefix(&s.dir)
        .ok()
        .filter(|rel| manifest::inside(&s.dir, &rel.to_string_lossy()).is_some())
        .context("the page isn't in its plugin's folder")?
        .to_string_lossy()
        .replace('\\', "/");
    let folder = s
        .dir
        .file_name()
        .context("no plugin folder")?
        .to_string_lossy()
        .into_owned();
    log!("plugin page {folder}/{rel}: starting");
    let connect = json!({ "port": s.port, "uuid": s.uuid, "event": s.event, "info": s.info });
    let url = format!("{ORIGIN}/{}#{}", encode(&rel), encode(&connect.to_string()));

    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title(format!("MisterHUB plugin {folder}"))
        .with_visible(false)
        .build(&event_loop)
        .context("creating the page's window")?;
    let data_dir = crate::dirs::browser(&Path::new("PluginPages").join(&folder));
    let mut context = WebContext::new(data_dir);
    let dir = s.dir.clone();
    let builder = WebViewBuilder::new_with_web_context(&mut context);
    #[cfg(windows)]
    let builder = builder.with_additional_browser_args(BROWSER_ARGS);
    let builder = builder
        .with_custom_protocol("mhplugin".into(), move |_, req| {
            let path = super::percent_decode(req.uri().path());
            match manifest::inside(&dir, path.trim_start_matches('/')) {
                Some(file) if file.is_file() => {
                    let mut answer = file_response(&file);
                    // Another site shown in it could read what any server answers, too.
                    answer.headers_mut().insert(
                        "Content-Security-Policy",
                        wry::http::HeaderValue::from_static("frame-src 'self' data: blob:"),
                    );
                    answer
                }
                _ => super::status(404),
            }
        })
        // The page stays on its plugin's files; links go nowhere.
        .with_navigation_handler(|url| url.starts_with(&format!("{ORIGIN}/")))
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_devtools(cfg!(debug_assertions))
        .with_url(url);
    let _webview = super::build_webview(builder, &window).context(super::WEBVIEW_MISSING)?;
    event_loop.run(move |_, _, flow| {
        *flow = ControlFlow::Wait;
    });
}

fn parse(args: &[OsString]) -> anyhow::Result<Start> {
    let [dir, page, rest @ ..] = args else {
        bail!(
            "usage: {FLAG} <plugin folder> <page> -port <port> -pluginUUID <uuid> -registerEvent <event> -info <json>"
        );
    };
    let (mut port, mut uuid, mut event, mut info) = (None, None, None, None);
    for pair in rest.chunks(2) {
        let [k, v] = pair else {
            bail!("{} has no value", pair[0].to_string_lossy());
        };
        let v = v.to_string_lossy().into_owned();
        match k.to_string_lossy().as_ref() {
            "-port" => port = Some(v.parse::<u16>().context("-port")?),
            "-pluginUUID" => uuid = Some(v),
            "-registerEvent" => event = Some(v),
            "-info" => info = Some(serde_json::from_str(&v).context("-info")?),
            _ => {}
        }
    }
    Ok(Start {
        dir: PathBuf::from(dir),
        page: PathBuf::from(page),
        port: port.context("no -port")?,
        uuid: uuid.context("no -pluginUUID")?,
        event: event.context("no -registerEvent")?,
        info: info.unwrap_or_else(|| json!({})),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_plugin_host_passes() {
        let args: Vec<OsString> = [
            r"C:\p\com.t.sdPlugin",
            r"C:\p\com.t.sdPlugin\index.html",
            "-port",
            "28196",
            "-pluginUUID",
            "abc",
            "-registerEvent",
            "registerPlugin",
            "-info",
            r#"{"plugin":{"uuid":"com.t"}}"#,
        ]
        .iter()
        .map(OsString::from)
        .collect();
        let s = parse(&args).unwrap();
        assert_eq!(s.port, 28196);
        assert_eq!(s.uuid, "abc");
        assert_eq!(s.event, "registerPlugin");
        assert_eq!(s.info["plugin"]["uuid"], "com.t");
        assert!(parse(&args[..3]).is_err());
    }
}
