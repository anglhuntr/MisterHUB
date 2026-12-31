//! Icons on keys.
//!
//! A config names an icon one of three ways:
//!
//! - `icon = "mute"`: one of the [`COMMON`] icons, which each system draws with its own icon
//!   font (Segoe Fluent Icons on Windows) and, where that font lacks it, from the Tabler pack.
//!   A profile using these looks the same wherever it goes.
//! - `icon = "tabler:brand-spotify"` or `"tabler-filled:heart"`: any icon of the
//!   [Tabler Icons](https://tabler.io/icons) pack (MIT), which is built in (`icons/tabler`).
//!   Being a plain font file, it draws the same on every system.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use ab_glyph::{Font, FontVec};
use serde::{Deserialize, Deserializer};

use crate::config::KeyStyle;
use crate::render::IconArt;

/// A common icon: its name in configs, its code in Segoe Fluent Icons, and its Tabler name.
#[derive(Debug, PartialEq, Eq)]
pub struct Common {
    pub name: &'static str,
    pub windows: u32,
    pub tabler: &'static str,
}

const fn c(name: &'static str, windows: u32, tabler: &'static str) -> Common {
    Common {
        name,
        windows,
        tabler,
    }
}

/// Every code here is in the Segoe Fluent Icons that comes with Windows 11, and every Tabler
/// name in Tabler Icons 3.59 (both checked against the fonts when this list was made).
pub const COMMON: &[Common] = &[
    c("play", 0xE768, "player-play"),
    c("pause", 0xE769, "player-pause"),
    c("stop", 0xE71A, "player-stop"),
    c("previous", 0xE892, "player-skip-back"),
    c("next", 0xE893, "player-skip-forward"),
    c("shuffle", 0xE8B1, "arrows-shuffle"),
    c("repeat", 0xE8EE, "repeat"),
    c("record", 0xE7C8, "player-record"),
    c("volume", 0xE767, "volume"),
    c("volume-low", 0xE993, "volume-2"),
    c("mute", 0xE74F, "volume-off"),
    c("mic", 0xE720, "microphone"),
    c("mic-off", 0xEC54, "microphone-off"),
    c("headphones", 0xE7F6, "headphones"),
    c("mixer", 0xE9E9, "adjustments"),
    c("speaker", 0xE7F5, "device-speaker"),
    c("music", 0xEC4F, "music"),
    c("video", 0xE714, "video"),
    c("camera", 0xE722, "camera"),
    c("photo", 0xE91B, "photo"),
    c("screenshot", 0xF7ED, "screenshot"),
    c("stream", 0xE93E, "broadcast"),
    c("settings", 0xE713, "settings"),
    c("home", 0xE80F, "home"),
    c("folder", 0xE8B7, "folder"),
    c("document", 0xE8A5, "file-text"),
    c("mail", 0xE715, "mail"),
    c("web", 0xE774, "world"),
    c("link", 0xE71B, "link"),
    c("share", 0xE72D, "share"),
    c("download", 0xE896, "download"),
    c("upload", 0xE898, "upload"),
    c("print", 0xE749, "printer"),
    c("search", 0xE721, "search"),
    c("lock", 0xE72E, "lock"),
    c("unlock", 0xE785, "lock-open"),
    c("refresh", 0xE72C, "refresh"),
    c("add", 0xE710, "plus"),
    c("remove", 0xE738, "minus"),
    c("delete", 0xE74D, "trash"),
    c("edit", 0xE70F, "pencil"),
    c("save", 0xE74E, "device-floppy"),
    c("copy", 0xE8C8, "copy"),
    c("paste", 0xE77F, "clipboard"),
    c("cut", 0xE8C6, "cut"),
    c("undo", 0xE7A7, "arrow-back-up"),
    c("redo", 0xE7A6, "arrow-forward-up"),
    c("calendar", 0xE787, "calendar"),
    c("clock", 0xE917, "clock"),
    c("stopwatch", 0xE916, "stopwatch"),
    c("brightness", 0xE706, "sun"),
    c("light", 0xEA80, "bulb"),
    c("power", 0xE7E8, "power"),
    c("keyboard", 0xE765, "keyboard"),
    c("mouse", 0xE962, "mouse"),
    c("game", 0xE7FC, "device-gamepad-2"),
    c("chat", 0xE8F2, "message-circle"),
    c("phone", 0xE717, "phone"),
    c("person", 0xE77B, "user"),
    c("people", 0xE716, "users"),
    c("heart", 0xEB51, "heart"),
    c("star", 0xE734, "star"),
    c("flag", 0xE7C1, "flag"),
    c("pin", 0xE718, "pin"),
    c("check", 0xE73E, "check"),
    c("close", 0xE711, "x"),
    c("warning", 0xE7BA, "alert-triangle"),
    c("info", 0xE946, "info-circle"),
    c("help", 0xE897, "help-circle"),
    c("bolt", 0xE945, "bolt"),
    c("code", 0xE943, "code"),
    c("terminal", 0xE756, "terminal-2"),
    c("monitor", 0xE7F4, "device-desktop"),
    c("fullscreen", 0xE740, "maximize"),
    c("window", 0xE78B, "app-window"),
    c("eye", 0xE890, "eye"),
    c("eye-off", 0xED1A, "eye-off"),
    c("up", 0xE74A, "arrow-up"),
    c("down", 0xE74B, "arrow-down"),
    c("back", 0xE72B, "arrow-left"),
    c("forward", 0xE72A, "arrow-right"),
    c("zoom-in", 0xE8A3, "zoom-in"),
    c("zoom-out", 0xE71F, "zoom-out"),
    c("cloud", 0xE753, "cloud"),
    c("wifi", 0xE701, "wifi"),
    c("bluetooth", 0xE702, "bluetooth"),
    c("robot", 0xE99A, "robot"),
    c("bug", 0xEBE8, "bug"),
    c("calculator", 0xE8EF, "calculator"),
    c("cart", 0xE719, "shopping-cart"),
    c("plane", 0xE709, "plane"),
    c("car", 0xE804, "car"),
    c("train", 0xE7C0, "train"),
];

/// An icon as MisterHUB draws it itself, solid, for keys in a style: SVG paths on a square of
/// 32. Settings draws them too. There's one for each [`COMMON`] icon, under its name, and for
/// things Tabler has only thin icons of, under names such as `tabler:backpack`.
#[derive(Debug, Default, PartialEq)]
pub struct Solid {
    /// Filled, by the even-odd rule.
    pub fill: Option<String>,
    /// A line 3.2 wide.
    pub stroke: Option<String>,
    /// A line cut out of the rest.
    pub cut: Option<String>,
    /// A line through it all, with room round it.
    pub slash: Option<String>,
}

/// Every [`Solid`] icon: `{ name: [fill, stroke, cut, slash] }`, an empty one for none.
pub const SOLID_JSON: &str = include_str!("icons/solid.json");

impl Solid {
    /// The one that draws `icon`, if MisterHUB has it. A Tabler outline that's a common icon's
    /// too is drawn as that one.
    pub fn of(icon: &IconName) -> Option<&'static Solid> {
        match icon {
            IconName::Common(c) => Self::named(c.name),
            IconName::Tabler { filled: true, .. } | IconName::Picture(_) => None,
            IconName::Tabler { name, .. } => Self::named(&format!("tabler:{name}")).or_else(|| {
                let common = COMMON.iter().find(|c| c.tabler == name)?;
                Self::named(common.name)
            }),
        }
    }

    /// The ones for Tabler icons, by those icons' names, for Settings.
    pub fn tabler_ones() -> serde_json::Value {
        let all: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(SOLID_JSON).unwrap_or_default();
        all.into_iter()
            .filter(|(name, _)| name.starts_with("tabler:"))
            .collect::<serde_json::Map<_, _>>()
            .into()
    }

    pub fn named(name: &str) -> Option<&'static Solid> {
        static ALL: OnceLock<HashMap<String, Solid>> = OnceLock::new();
        ALL.get_or_init(|| {
            let all: HashMap<String, Vec<String>> =
                serde_json::from_str(SOLID_JSON).unwrap_or_default();
            all.into_iter()
                .map(|(name, paths)| {
                    let mut paths = paths.into_iter().map(|p| Some(p).filter(|p| !p.is_empty()));
                    let mut next = || paths.next().flatten();
                    let icon = Solid {
                        fill: next(),
                        stroke: next(),
                        cut: next(),
                        slash: next(),
                    };
                    (name, icon)
                })
                .collect()
        })
        .get(name)
    }
}

/// An icon a config names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IconName {
    Common(&'static Common),
    Tabler {
        filled: bool,
        name: String,
    },
    /// Someone's own picture or logo: `"picture:logos/mine.png"`.
    Picture(OwnPicture),
}

/// How an icon that's a picture file starts.
pub const PICTURE: &str = "picture:";

/// A picture used as an icon, read when it's first drawn.
#[derive(Debug, Clone)]
pub struct OwnPicture {
    pub path: PathBuf,
    read: OnceLock<Option<Box<image::RgbaImage>>>,
}

impl OwnPicture {
    /// Large enough for the dial, and for a key on a sharp screen.
    const PX: u32 = 192;

    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            read: OnceLock::new(),
        }
    }

    /// The picture, or the first one of a GIF; `None` when it can't be read.
    fn art(&self) -> Option<&image::RgbaImage> {
        use crate::render::{Picture, load_picture};
        let read = || {
            // Its place was checked when the config was read (Config::resolve_paths).
            let img = match load_picture(&self.path, (Self::PX, Self::PX)) {
                Ok(Picture::Still(img)) => img,
                Ok(Picture::Moving(frames)) => frames.into_iter().next()?.0,
                Err(e) => {
                    crate::log!("icon: {e:#}");
                    return None;
                }
            };
            Some(Box::new(img.to_rgba8()))
        };
        self.read.get_or_init(read).as_deref()
    }
}

impl PartialEq for OwnPicture {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
}

impl Eq for OwnPicture {}

impl IconName {
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let tabler = |filled: bool, name: &str| {
            let ok = !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
            if ok {
                Ok(Self::Tabler {
                    filled,
                    name: name.to_owned(),
                })
            } else {
                Err(format!(
                    "icon {s:?}: a Tabler name looks like \"tabler:player-play\""
                ))
            }
        };
        if let Some(path) = s.strip_prefix(PICTURE) {
            return match path.trim() {
                "" => Err(format!("icon {s:?} names no picture")),
                path => Ok(Self::Picture(OwnPicture::new(path.into()))),
            };
        }
        if let Some(name) = s.strip_prefix("tabler-filled:") {
            return tabler(true, name);
        }
        if let Some(name) = s.strip_prefix("tabler:") {
            return tabler(false, name);
        }
        COMMON
            .iter()
            .find(|c| c.name == s)
            .map(Self::Common)
            .ok_or_else(|| {
                format!(
                    "icon {s:?} isn't one of MisterHUB's icons (such as \"mute\" or \"play\"); \
                     for a Tabler icon write \"tabler:{s}\""
                )
            })
    }
}

impl std::fmt::Display for IconName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Common(c) => f.write_str(c.name),
            Self::Tabler {
                filled: false,
                name,
            } => write!(f, "tabler:{name}"),
            Self::Tabler { filled: true, name } => write!(f, "tabler-filled:{name}"),
            Self::Picture(p) => write!(f, "{PICTURE}{}", p.path.display()),
        }
    }
}

impl<'de> Deserialize<'de> for IconName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// Tabler Icons 3.59.0, built in as published (npm's `@tabler/icons-webfont`), so a profile's
/// icons show on every PC with nothing to download.
pub const OUTLINE_TTF: &[u8] = include_bytes!("icons/tabler/tabler-icons.ttf");
pub const FILLED_TTF: &[u8] = include_bytes!("icons/tabler/tabler-icons-filled.ttf");
const OUTLINE_CSS: &str = include_str!("icons/tabler/tabler-icons.min.css");
const FILLED_CSS: &str = include_str!("icons/tabler/tabler-icons-filled.min.css");

/// The icon names in one of Tabler's style sheets, with their characters, in the sheet's order.
fn names_in_css(css: &str) -> Vec<(String, char)> {
    let mut out = Vec::new();
    let mut rest = css;
    while let Some(i) = rest.find(".ti-") {
        rest = &rest[i + 4..];
        let Some(end) = rest.find(":before{content:\"\\") else {
            continue;
        };
        let name = &rest[..end];
        let after = &rest[end + ":before{content:\"\\".len()..];
        let hex: String = after.chars().take_while(char::is_ascii_hexdigit).collect();
        if name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
        {
            out.push((name.to_owned(), ch));
        }
        rest = after;
    }
    out
}

/// One style of the Tabler pack: its font and names.
pub struct Pack {
    font: FontVec,
    /// In the pack's own order, for the icon picker.
    pub list: Vec<(String, char)>,
    names: HashMap<String, char>,
}

impl Pack {
    fn read(font: &[u8], css: &str) -> Self {
        let list = names_in_css(css);
        Self {
            font: FontVec::try_from_vec(font.to_vec()).expect("Tabler's font reads (tested)"),
            names: list.iter().cloned().collect(),
            list,
        }
    }

    /// Read once, when an icon is first drawn or listed.
    pub fn outline() -> &'static Self {
        static PACK: OnceLock<Pack> = OnceLock::new();
        PACK.get_or_init(|| Self::read(OUTLINE_TTF, OUTLINE_CSS))
    }

    pub fn filled() -> &'static Self {
        static PACK: OnceLock<Pack> = OnceLock::new();
        PACK.get_or_init(|| Self::read(FILLED_TTF, FILLED_CSS))
    }

    fn glyph(&self, name: &str) -> Option<(&FontVec, char)> {
        let ch = *self.names.get(name)?;
        has(&self.font, ch).then_some((&self.font, ch))
    }
}

/// The icon fonts: this computer's own, and Tabler's.
#[derive(Default)]
pub struct Icons {
    system: Option<FontVec>,
}

/// The system's icon font: Segoe Fluent Icons on Windows 11, Segoe MDL2 Assets on Windows 10
/// (which has most of the same codes). Other systems get theirs when MisterHUB runs on them.
fn system_font() -> Option<FontVec> {
    if !cfg!(windows) {
        return None;
    }
    let fonts = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into()))
        .join("Fonts");
    ["SegoeIcons.ttf", "segmdl2.ttf"]
        .iter()
        .find_map(|f| FontVec::try_from_vec(std::fs::read(fonts.join(f)).ok()?).ok())
}

impl Icons {
    pub fn load() -> Self {
        Self {
            system: system_font(),
        }
    }

    /// What draws `icon` on a key in `style`: in every style but the classic one, MisterHUB's
    /// own solid icon where it has one, and Tabler's other outlines with thicker lines.
    /// A picture is drawn as it is in every style.
    pub fn art<'a>(&'a self, icon: &'a IconName, style: KeyStyle) -> Option<IconArt<'a>> {
        if let IconName::Picture(p) = icon {
            return p.art().map(IconArt::Picture);
        }
        if style == KeyStyle::Classic {
            return self.glyph(icon).map(IconArt::from);
        }
        if let Some(solid) = Solid::of(icon) {
            return Some(IconArt::Solid(solid));
        }
        let (font, ch) = self.glyph(icon)?;
        Some(match icon {
            IconName::Tabler { filled: false, .. } => IconArt::Lines(font, ch),
            _ => IconArt::Glyph(font, ch),
        })
    }

    /// The font and character that draw `icon` here, if any does.
    pub fn glyph(&self, icon: &IconName) -> Option<(&FontVec, char)> {
        match icon {
            IconName::Common(c) => {
                let system = self.system.as_ref().and_then(|f| {
                    let ch = char::from_u32(c.windows)?;
                    has(f, ch).then_some((f, ch))
                });
                system.or_else(|| Pack::outline().glyph(c.tabler))
            }
            IconName::Tabler { filled, name } => if *filled {
                Pack::filled()
            } else {
                Pack::outline()
            }
            .glyph(name),
            IconName::Picture(_) => None,
        }
    }
}

fn has(f: &FontVec, ch: char) -> bool {
    f.glyph_id(ch).0 != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabler_outlines_are_drawn_solid_where_theres_a_solid_one() {
        let solid = |name: &str| Solid::of(&IconName::parse(name).unwrap());
        assert!(solid("tabler:backpack").is_some());
        // The same picture as the common icon.
        assert_eq!(solid("tabler:player-play"), Solid::named("play"));
        assert_eq!(solid("play"), Solid::named("play"));
        // The filled ones are solid already, and these are lines whatever draws them.
        assert!(solid("tabler-filled:backpack").is_none());
        assert!(solid("tabler:square").is_none());
        // Every one is for a name a config can use, and none is hidden by a common icon.
        let ones = Solid::tabler_ones();
        assert!(ones.as_object().unwrap().len() > 80);
        for name in ones.as_object().unwrap().keys() {
            assert!(solid(name).is_some(), "{name}");
        }
        // Classic keys keep Tabler's own.
        let icons = Icons::load();
        let icon = IconName::parse("tabler:backpack").unwrap();
        let art = |style| icons.art(&icon, style);
        assert!(matches!(art(KeyStyle::Classic), Some(IconArt::Glyph(..))));
        assert!(matches!(art(KeyStyle::Glow), Some(IconArt::Solid(_))));
    }

    #[test]
    fn tabler_is_built_in_as_published() {
        use sha2::{Digest, Sha256};
        for (bytes, sha) in [
            (
                OUTLINE_TTF,
                "8a50916a8e5aca826f27d5d5e469e0ea6c66d0bd39f39f3b5f87e28fa213713a",
            ),
            (
                FILLED_TTF,
                "209f8b15c350caace6cadb1f0fc6a36aa0c1b0b8a33d4a3fd4c0e85f4740a105",
            ),
            (
                OUTLINE_CSS.as_bytes(),
                "990f59426d86b94676c0e19582a41c4c856fdfff14e98cc148f95318a3f5520d",
            ),
            (
                FILLED_CSS.as_bytes(),
                "764950c726c727572e9bc56bb5c6f43b118f14e1c241e816ccc1fd2963835a33",
            ),
        ] {
            let hash: String = Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            assert_eq!(hash, sha);
        }
        // What the picker lists can be drawn.
        for (pack, least) in [(Pack::outline(), 5000), (Pack::filled(), 1000)] {
            assert!(pack.list.len() > least, "{}", pack.list.len());
            for (name, _) in &pack.list {
                assert!(pack.glyph(name).is_some(), "{name}");
            }
        }
        // Where the system has no icon for a common one, Tabler does.
        for c in COMMON {
            assert!(Pack::outline().glyph(c.tabler).is_some(), "{}", c.name);
        }
    }

    /// A key taken from the list in Settings with an icon that isn't one can't be saved.
    #[test]
    fn settings_names_icons_that_there_are() {
        let ui = include_str!("settings/ui/app.js");
        let named = ui.split("icon: '").skip(1);
        let names: Vec<&str> = named.filter_map(|n| n.split('\'').next()).collect();
        assert!(names.len() > 50);
        for name in names {
            assert!(IconName::parse(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn names_parse_and_print() {
        let mute = IconName::parse("mute").unwrap();
        assert!(matches!(mute, IconName::Common(c) if c.windows == 0xE74F));
        assert_eq!(mute.to_string(), "mute");
        let heart = IconName::parse("tabler-filled:heart").unwrap();
        assert_eq!(
            heart,
            IconName::Tabler {
                filled: true,
                name: "heart".into()
            }
        );
        assert_eq!(heart.to_string(), "tabler-filled:heart");
        assert!(IconName::parse("tabler:Bad Name").is_err());
        assert!(
            IconName::parse("no-such-icon")
                .unwrap_err()
                .contains("tabler:no-such-icon")
        );
    }

    #[test]
    fn the_common_list_has_no_repeats() {
        for (i, a) in COMMON.iter().enumerate() {
            assert!(
                COMMON[..i].iter().all(|b| b.name != a.name),
                "{} twice",
                a.name
            );
        }
    }

    #[test]
    fn names_come_out_of_tablers_css() {
        let css = r#"@font-face{font-family:"x"}.ti-a-b:before{content:"\ec36"}.ti-abacus:before{content:"\f05c"}.ti-x:hover{}"#;
        assert_eq!(
            names_in_css(css),
            vec![("a-b".into(), '\u{ec36}'), ("abacus".into(), '\u{f05c}')]
        );
    }

    #[test]
    fn windows_draws_the_common_icons() {
        let icons = Icons {
            system: system_font(),
        };
        if icons.system.is_none() {
            return;
        }
        let missing: Vec<&str> = COMMON
            .iter()
            .filter(|c| icons.glyph(&IconName::Common(c)).is_none())
            .map(|c| c.name)
            .collect();
        assert!(
            missing.is_empty(),
            "not in this Windows' icon font: {missing:?}"
        );
    }
}
