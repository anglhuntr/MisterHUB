//! Stream Deck plugins: programs made for Elgato's Stream Deck app, run by MisterHUB for the
//! keys, the dial and the knobs.
//!
//! Written from Elgato's public SDK documentation (registration, the events each side sends,
//! the manifest and the property inspector). Each plugin is a folder `<uuid>.sdPlugin` under
//! `Plugins` beside the config. The service starts each one with `-port -pluginUUID
//! -registerEvent -info`; the plugin connects back over a WebSocket on 127.0.0.1 and the two
//! trade JSON events. Settings pages (property inspectors) run in the settings window and
//! connect to the same socket.
//!
//! - [`manifest`]: reading a plugin's `manifest.json`, and how to start it.
//! - [`install`]: unpacking `.streamDeckPlugin` files, and Node.js for plugins written in it.
//! - [`host`]: the WebSocket server and the plugin processes.
//! - [`deck`]: the protocol, on the service's thread: what each control sends, and what the
//!   plugins draw.
//! - [`draw`]: key faces and dial screens from what plugins send.

pub mod deck;
pub mod draw;
pub mod host;
pub mod install;
pub mod manifest;

use std::path::{Path, PathBuf};

/// Where plugins live: `Plugins` beside the config.
pub fn dir(config: &Path) -> PathBuf {
    config.with_file_name("Plugins")
}

/// Plugin files waiting for the service to install them.
pub fn incoming_dir(config: &Path) -> PathBuf {
    dir(config).join(".incoming")
}

/// Plugins waiting for the service to remove them (one empty file per plugin UUID).
pub fn removing_dir(config: &Path) -> PathBuf {
    dir(config).join(".remove")
}

/// Settings for new uses of plugin actions (copied or imported), waiting for the service, which
/// keeps them: one file per id.
pub fn new_settings_dir(config: &Path) -> PathBuf {
    dir(config).join(".settings")
}

/// What the service tells the settings window: the socket's port, the secret property
/// inspectors register with, and each plugin's state.
pub fn status_path(config: &Path) -> PathBuf {
    config.with_file_name("plugin-host.json")
}

/// Settings plugins keep, per action and per plugin.
pub fn settings_path(config: &Path) -> PathBuf {
    config.with_file_name("plugin-settings.json")
}

/// Logs of what plugins print.
pub fn log_dir() -> Option<PathBuf> {
    crate::dirs::local().map(|d| d.join("plugins"))
}

/// The device plugins are told about: a 5 × 3 keypad with encoders, like a Stream Deck +.
pub const DEVICE_ID: &str = "MISTERHUB0001";
pub const DEVICE_NAME: &str = "MasterHUB";
/// Stream Deck + (keys and encoders), so plugins offer their dial actions.
pub const DEVICE_TYPE: u8 = 7;
