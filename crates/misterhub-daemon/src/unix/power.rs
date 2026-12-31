//! Lights out with the computer. On Windows the hub goes dark when the PC sleeps, shuts down or
//! turns its monitors off; macOS and Linux don't tell MisterHUB yet, so the hub stays as it is
//! until MisterHUB itself stops.

use std::sync::mpsc::Sender;

use crate::service::Command;

/// Start listening, passing what happens to the service through `commands`.
pub fn watch(_commands: Sender<Command>) {}

/// Whether the computer is locked: never known here.
pub fn locked() -> bool {
    false
}
