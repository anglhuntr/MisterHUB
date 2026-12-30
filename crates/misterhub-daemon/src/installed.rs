//! The apps installed on this PC, as the Start menu's All apps lists them: their names, how to
//! open them and their icons.
//!
//! An app's icon is read from Windows when a key or Settings needs it and kept in memory only.
//! MisterHUB never stores or shares an app's logo: a key names the app (`app_icon = "spotify"`),
//! and each PC draws its own copy of that app's icon, or the key's own icon when the app isn't
//! there.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use image::RgbaImage;
use serde::Serialize;

/// An installed app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct App {
    /// Its name as the Start menu shows it, such as `Firefox`.
    pub name: String,
    /// The Start menu's id for it: `explorer.exe shell:AppsFolder\<id>` opens it.
    pub id: String,
    /// Its program file's name without `.exe`, as profiles that follow the app name it, when
    /// Windows says (Store apps don't).
    pub program: Option<String>,
}

/// How long a listing is used before Settings asks Windows again.
const STALE: Duration = Duration::from_secs(120);

#[derive(Default)]
struct Cache {
    at: Option<Instant>,
    apps: Arc<Vec<App>>,
    /// Icons by what asked for them (an app's id, or a name a key gives) and size.
    icons: HashMap<(String, u32), Option<Arc<RgbaImage>>>,
}

fn cache() -> MutexGuard<'static, Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// The installed apps, by name.
pub fn list() -> Arc<Vec<App>> {
    let fresh = cache().at.is_some_and(|t| t.elapsed() < STALE);
    if !fresh {
        let apps = Arc::new(platform::list());
        let mut c = cache();
        c.apps = apps;
        c.at = Some(Instant::now());
    }
    cache().apps.clone()
}

/// The apps found by the last look, without waiting for one: none before the first.
pub fn known() -> Arc<Vec<App>> {
    cache().apps.clone()
}

/// Look for apps installed or removed since, without holding anything up: at start and on a
/// config reload. If the list changed, icons are read again when next drawn.
pub fn refresh_in_background() {
    let _ = std::thread::Builder::new()
        .name("installed apps".into())
        .spawn(|| {
            let apps = platform::list();
            let mut c = cache();
            if c.at.is_none() || *c.apps != apps {
                c.apps = Arc::new(apps);
                c.icons.clear();
            }
            c.at = Some(Instant::now());
        });
}

/// A name as names are compared: letters and digits only, lower case, so `Apple Music`,
/// `applemusic` and `AppleMusic.exe`'s stem all match.
fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The app `name` means: its exact name, then its program, then its name written another way
/// (`applemusic` for Apple Music), then its id. Exact matches go first so that `Notepad` is
/// never Notepad++.
pub fn find<'a>(apps: &'a [App], name: &str) -> Option<&'a App> {
    let name = name.trim();
    let program = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".EXE"))
        .unwrap_or(name);
    let n = norm(name);
    if n.is_empty() {
        return None;
    }
    apps.iter()
        .find(|a| a.name.eq_ignore_ascii_case(name))
        .or_else(|| {
            apps.iter().find(|a| {
                a.program
                    .as_deref()
                    .is_some_and(|p| p.eq_ignore_ascii_case(program))
            })
        })
        .or_else(|| apps.iter().find(|a| norm(&a.name) == n))
        .or_else(|| apps.iter().find(|a| a.id.eq_ignore_ascii_case(name)))
}

/// The icon of the app `name` means, `size` pixels across, if it's installed. A program's own
/// path (one added to the Apps list by hand) gives that program's icon.
pub fn icon_for(name: &str, size: u32) -> Option<Arc<RgbaImage>> {
    if is_program_path(name) {
        return program_icon(name, size);
    }
    let key = (format!("name:{}", norm(name)), size);
    if let Some(hit) = cache().icons.get(&key) {
        return hit.clone();
    }
    let apps = list();
    let got = find(&apps, name)
        .and_then(|a| platform::icon(&a.id, size))
        .map(Arc::new);
    cache().icons.insert(key, got.clone());
    got
}

/// Whether `s` names a program file by its full path: what a program added by hand keeps in
/// `app_icon`. Only programs and shortcuts to them, so a page can't ask for any file's picture.
fn is_program_path(s: &str) -> bool {
    let p = Path::new(s.trim());
    // Not on another computer: looking there would make Windows sign in to it.
    p.is_absolute()
        && !crate::config::is_network_path(s)
        && p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            ["exe", "lnk", "bat", "cmd"]
                .iter()
                .any(|x| e.eq_ignore_ascii_case(x))
        })
}

/// The icon Windows shows for the program at `path`.
fn program_icon(path: &str, size: u32) -> Option<Arc<RgbaImage>> {
    let path = path.trim();
    let key = (format!("path:{}", path.to_lowercase()), size);
    if let Some(hit) = cache().icons.get(&key) {
        return hit.clone();
    }
    let got = Path::new(path)
        .is_file()
        .then(|| platform::file_icon(path, size))
        .flatten()
        .map(Arc::new);
    cache().icons.insert(key, got.clone());
    got
}

/// The icon of the app with Start menu id `id`, as a PNG, for Settings.
pub fn icon_png(id: &str, size: u32) -> Option<Vec<u8>> {
    let key = (format!("id:{id}"), size);
    let cached = cache().icons.get(&key).cloned();
    let img = match cached {
        Some(hit) => hit,
        None => {
            // Only ids Windows listed: a page can't make MisterHUB open anything else.
            let known = list().iter().any(|a| a.id == id);
            let got = known
                .then(|| platform::icon(id, size))
                .flatten()
                .map(Arc::new);
            cache().icons.insert(key, got.clone());
            got
        }
    }?;
    png(&img)
}

/// The icon of the app `name` means, as a PNG, for Settings' key previews.
pub fn named_icon_png(name: &str, size: u32) -> Option<Vec<u8>> {
    png(icon_for(name, size)?.as_ref())
}

fn png(img: &RgbaImage) -> Option<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// Start menu entries that aren't apps: uninstallers, read-mes, links to websites.
const NOT_APPS: &[&str] = &[
    "uninstall",
    "readme",
    "read me",
    "release notes",
    "documentation",
    "website",
    "manual",
    "license",
];

/// An entry as an app, or None for one that isn't (a document, a web link, an uninstaller).
/// `target` is the file a shortcut opens, when it opens one.
fn keep(name: String, id: String, target: Option<String>) -> Option<App> {
    let lower = name.to_lowercase();
    if name.trim().is_empty() || NOT_APPS.iter().any(|w| lower.contains(w)) {
        return None;
    }
    // A part of Windows itself (File Explorer, Control Panel, Run): no file, but an app.
    if target.as_deref().is_some_and(|t| t.starts_with("::")) {
        let program = (id == "Microsoft.Windows.Explorer").then(|| "explorer".to_owned());
        return Some(App { name, id, program });
    }
    // A game launcher's shortcut (steam://rungameid/...): an app, opened by its launcher.
    if let Some(scheme) = target
        .as_deref()
        .and_then(|t| t.split_once("://"))
        .map(|(s, _)| s)
    {
        let web = ["http", "https", "ftp", "file", "mailto"]
            .iter()
            .any(|w| scheme.eq_ignore_ascii_case(w));
        return (!web && !scheme.is_empty()).then_some(App {
            name,
            id,
            program: None,
        });
    }
    let file = target
        .filter(|t| !t.is_empty())
        .or_else(|| (id.contains('\\') || id.contains('/')).then(|| id.clone()));
    let program = match file {
        Some(f) => {
            let p = Path::new(&f);
            let ext = p.extension()?.to_str()?.to_ascii_lowercase();
            let stem = p.file_stem()?.to_string_lossy().into_owned();
            // A shortcut through explorer.exe opens a folder, not an app.
            if ext != "exe" || stem.eq_ignore_ascii_case("explorer") {
                return None;
            }
            Some(stem)
        }
        None => None,
    };
    Some(App { name, id, program })
}

/// Pixels of a 32-bit Windows bitmap (blue, green, red, alpha) as RGBA. Icons come with their
/// colours already multiplied by alpha, which is undone; old icons with no alpha are opaque.
fn rgba_from_bgra(mut px: Vec<u8>, w: u32, h: u32) -> Option<RgbaImage> {
    let any_alpha = px.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
    let premultiplied = any_alpha
        && px
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]);
    for p in px.as_chunks_mut::<4>().0 {
        let [b, g, r, a] = *p;
        let a = if any_alpha { a } else { 255 };
        let un = |c: u8| {
            if premultiplied && a > 0 {
                ((u16::from(c) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8
            } else {
                c
            }
        };
        p.copy_from_slice(&[un(r), un(g), un(b), a]);
    }
    RgbaImage::from_raw(w, h, px)
}

#[cfg(windows)]
mod platform {
    use image::RgbaImage;
    use windows::Win32::Foundation::{PROPERTYKEY, SIZE};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC,
        GetDIBits, GetObjectW, HBITMAP, HGDIOBJ, ReleaseDC,
    };
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItem2,
        IShellItemImageFactory, KF_FLAG_DEFAULT, SHCreateItemFromParsingName, SHGetKnownFolderItem,
        SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
    };
    use windows::core::{GUID, HSTRING, Interface, PWSTR};

    use super::App;

    /// System.Link.TargetParsingPath: the file a shortcut opens.
    const TARGET_PATH: PROPERTYKEY = PROPERTYKEY {
        fmtid: GUID::from_u128(0xB9B4B3FC_2B51_4A42_B5D8_324146AFCF25),
        pid: 2,
    };

    fn com() {
        // Already set up on this thread is fine too.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    }

    fn take(p: PWSTR) -> String {
        let s = unsafe { p.to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
        s
    }

    pub fn list() -> Vec<App> {
        com();
        let mut out = Vec::new();
        let Ok(folder) = (unsafe {
            SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
        }) else {
            return out;
        };
        let Ok(items) =
            (unsafe { folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) })
        else {
            return out;
        };
        loop {
            let mut one = [None];
            let mut n = 0u32;
            if unsafe { items.Next(&mut one, Some(&mut n)) }.is_err() || n == 0 {
                break;
            }
            let Some(item) = one[0].take() else { break };
            let Ok(name) = (unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY) }).map(take) else {
                continue;
            };
            let Ok(id) = (unsafe { item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING) }).map(take)
            else {
                continue;
            };
            let target = item
                .cast::<IShellItem2>()
                .ok()
                .and_then(|i| unsafe { i.GetString(&TARGET_PATH) }.ok())
                .map(take);
            if let Some(app) = super::keep(name, id, target) {
                out.push(app);
            }
        }
        out.sort_by_key(|a| a.name.to_lowercase());
        out.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
        out
    }

    pub fn icon(id: &str, size: u32) -> Option<RgbaImage> {
        shell_icon(&format!("shell:AppsFolder\\{id}"), size)
    }

    pub fn file_icon(path: &str, size: u32) -> Option<RgbaImage> {
        shell_icon(path, size)
    }

    /// The icon of the shell item `name` parses to: a Start menu entry or a file.
    fn shell_icon(name: &str, size: u32) -> Option<RgbaImage> {
        com();
        let path = HSTRING::from(name);
        let item: IShellItem = unsafe { SHCreateItemFromParsingName(&path, None) }.ok()?;
        let factory: IShellItemImageFactory = item.cast().ok()?;
        let side = i32::try_from(size).ok()?;
        let bmp = unsafe {
            factory.GetImage(
                SIZE { cx: side, cy: side },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
        }
        .ok()?;
        let img = pixels(bmp);
        let _ = unsafe { DeleteObject(HGDIOBJ(bmp.0)) };
        img
    }

    fn pixels(bmp: HBITMAP) -> Option<RgbaImage> {
        let mut info = BITMAP::default();
        let got = unsafe {
            GetObjectW(
                HGDIOBJ(bmp.0),
                size_of::<BITMAP>() as i32,
                Some((&mut info as *mut BITMAP).cast()),
            )
        };
        if got == 0 || info.bmWidth <= 0 || info.bmHeight == 0 {
            return None;
        }
        let (w, h) = (info.bmWidth, info.bmHeight.abs());
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                // Negative: rows from the top.
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let rows = unsafe {
            let dc = GetDC(None);
            let rows = GetDIBits(
                dc,
                bmp,
                0,
                h as u32,
                Some(px.as_mut_ptr().cast()),
                &mut bi,
                DIB_RGB_COLORS,
            );
            ReleaseDC(None, dc);
            rows
        };
        if rows == 0 {
            return None;
        }
        super::rgba_from_bgra(px, w as u32, h as u32)
    }
}

#[cfg(not(windows))]
mod platform {
    use super::App;
    use image::RgbaImage;

    pub fn list() -> Vec<App> {
        Vec::new()
    }

    pub fn icon(_id: &str, _size: u32) -> Option<RgbaImage> {
        None
    }

    pub fn file_icon(_path: &str, _size: u32) -> Option<RgbaImage> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, id: &str, program: Option<&str>) -> App {
        App {
            name: name.into(),
            id: id.into(),
            program: program.map(Into::into),
        }
    }

    #[cfg(windows)]
    #[test]
    fn only_apps_are_kept() {
        let ff = keep(
            "Firefox".into(),
            "308046B0AF4A39CB".into(),
            Some(r"C:\Program Files\Mozilla Firefox\firefox.exe".into()),
        )
        .unwrap();
        assert_eq!(ff.program.as_deref(), Some("firefox"));
        // A Store app: no program file to name.
        let calc = keep(
            "Calculator".into(),
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into(),
            None,
        )
        .unwrap();
        assert_eq!(calc.program, None);
        // Read-mes, web links and uninstallers aren't apps.
        assert!(
            keep(
                "Read me".into(),
                "x".into(),
                Some(r"C:\a\readme.txt".into())
            )
            .is_none()
        );
        assert!(
            keep(
                "Site".into(),
                "y".into(),
                Some("https://example.com".into())
            )
            .is_none()
        );
        // A game, through its launcher.
        let game = keep(
            "Factorio".into(),
            "steam-427520".into(),
            Some("steam://rungameid/427520".into()),
        )
        .unwrap();
        assert_eq!(game.program, None);
    }

    #[cfg(windows)]
    #[test]
    fn only_program_paths_give_a_file_icon() {
        assert!(is_program_path(r"C:\Tools\thing.exe"));
        assert!(is_program_path(r"C:\Tools\Thing.LNK"));
        assert!(!is_program_path("thing.exe"));
        assert!(!is_program_path(r"C:\Users\me\secret.txt"));
        assert!(!is_program_path("Firefox"));
        assert!(
            keep(
                "Uninstall Thing".into(),
                "z".into(),
                Some(r"C:\a\unins000.exe".into())
            )
            .is_none()
        );
        assert!(keep("Notes".into(), r"C:\a\notes.pdf".into(), None).is_none());
        // File Explorer is a part of Windows, with no file; a folder shortcut isn't an app.
        let fe = keep(
            "File Explorer".into(),
            "Microsoft.Windows.Explorer".into(),
            Some("::{52205FD8-5DFB-447D-801A-D0B52F2E83E1}".into()),
        )
        .unwrap();
        assert_eq!(fe.program.as_deref(), Some("explorer"));
        assert!(
            keep(
                "Windows Software Development Kit".into(),
                "Microsoft.AutoGenerated.{3B6E}".into(),
                Some(r"C:\WINDOWS\explorer.exe".into())
            )
            .is_none()
        );
    }

    #[test]
    fn names_find_their_app() {
        let apps = [
            app("Firefox", "308046B0AF4A39CB", Some("firefox")),
            app(
                "Apple Music",
                "AppleInc.AppleMusicWin_nzyj5cx40ttqa!App",
                None,
            ),
            app("Spotify", "Spotify", Some("Spotify")),
            app(
                "Notepad++",
                "{x}\\Notepad++\\notepad++.exe",
                Some("notepad++"),
            ),
            app(
                "Notepad",
                "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App",
                None,
            ),
        ];
        assert_eq!(find(&apps, "notepad").unwrap().name, "Notepad");
        assert_eq!(find(&apps, "notepad++").unwrap().name, "Notepad++");
        assert_eq!(find(&apps, "firefox").unwrap().name, "Firefox");
        assert_eq!(find(&apps, "firefox.exe").unwrap().name, "Firefox");
        assert_eq!(find(&apps, "applemusic").unwrap().name, "Apple Music");
        assert_eq!(find(&apps, "Apple Music").unwrap().name, "Apple Music");
        assert_eq!(find(&apps, "SPOTIFY").unwrap().name, "Spotify");
        assert!(find(&apps, "photoshop").is_none());
        assert!(find(&apps, "").is_none());
    }

    /// Lists this PC's apps and reads a few icons: `cargo test -p misterhubd installed --
    /// --ignored --nocapture`. Set MISTERHUB_ICONS_TO to a folder to save the icons there.
    #[test]
    #[ignore]
    fn lists_this_pcs_apps() {
        let apps = list();
        println!("{} apps", apps.len());
        for a in apps.iter() {
            println!(
                "{:40} {:20} {}",
                a.name,
                a.program.as_deref().unwrap_or("-"),
                a.id
            );
        }
        assert!(!apps.is_empty());
        let out = std::env::var_os("MISTERHUB_ICONS_TO").map(std::path::PathBuf::from);
        for name in [
            "File Explorer",
            "Notepad",
            "firefox",
            "Calculator",
            "Settings",
        ] {
            let icon = icon_for(name, 128);
            println!("{name}: {:?}", icon.as_ref().map(|i| i.dimensions()));
            if let (Some(icon), Some(dir)) = (icon, &out) {
                icon.save(dir.join(format!("{}.png", norm(name)))).unwrap();
            }
        }
    }

    /// Icons on a thread set up for multithreaded COM, as the hub's own thread is.
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn icons_on_a_multithreaded_thread() {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        std::thread::spawn(|| {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            for name in ["Settings", "Task Manager", "Run", "Calculator", "Firefox"] {
                println!(
                    "MTA {name}: {:?}",
                    icon_for(name, 128).map(|i| i.dimensions())
                );
            }
        })
        .join()
        .unwrap();
    }

    #[test]
    fn icon_pixels_come_out_straight() {
        // One opaque red pixel, one half-transparent white one (premultiplied: 128s).
        let img = rgba_from_bgra(vec![0, 0, 255, 255, 128, 128, 128, 128], 2, 1).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [255, 255, 255, 128]);
        // No alpha at all: an old icon, drawn opaque.
        let img = rgba_from_bgra(vec![10, 20, 30, 0], 1, 1).unwrap();
        assert_eq!(img.get_pixel(0, 0).0, [30, 20, 10, 255]);
    }
}
