//! What MisterHUB keeps between runs that isn't part of the config: the lights switch. It lives
//! in `%LOCALAPPDATA%\MisterHUB\state.toml`, so flipping it never touches a profile.

use std::path::PathBuf;

use serde::Deserialize;

use crate::config::LightSwitch;

#[derive(Debug, Default, Deserialize)]
struct State {
    #[serde(default)]
    lights: LightSwitch,
}

fn path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("MisterHUB").join("state.toml"))
}

fn read(text: &str) -> LightSwitch {
    toml::from_str::<State>(text).unwrap_or_default().lights
}

fn write(lights: LightSwitch) -> String {
    format!(
        "# MisterHUB's lights switch (on, dim or off), kept between runs.\nlights = \"{}\"\n",
        lights.name()
    )
}

/// The lights switch as it was last left: on when it was never set.
pub fn lights() -> LightSwitch {
    path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| read(&t))
        .unwrap_or_default()
}

pub fn set_lights(lights: LightSwitch) -> anyhow::Result<()> {
    let Some(p) = path() else {
        anyhow::bail!("%LOCALAPPDATA% is not set");
    };
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&p, write(lights))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_back() {
        for s in [LightSwitch::On, LightSwitch::Dim, LightSwitch::Off] {
            assert_eq!(read(&write(s)), s);
        }
        // Anything it can't read leaves the lights on.
        assert_eq!(read("lights = \"purple\""), LightSwitch::On);
        assert_eq!(read(""), LightSwitch::On);
    }
}
