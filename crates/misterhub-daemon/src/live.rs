//! Live readings for keys and the dial: the time, CPU, memory, GPU and disk load, the network, the
//! battery, and what's playing.
//!
//! A background thread takes them twice a second, so a slow answer (the GPU counters) never holds
//! up the deck. What's playing is asked on a thread of its own, as the app that's playing answers
//! that: one that hangs holds up nothing else. Volumes are read by the service itself, where the
//! actions that change them run, so they show at once.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use image::RgbImage;

use crate::config::Live;
use crate::log;

#[cfg(unix)]
use unix as sys;
#[cfg(windows)]
use win as sys;

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// The time, formatted the way Windows is set to (e.g. `14:05` or `2:05 PM`).
    pub time: String,
    /// Short weekday, e.g. `Tue`.
    pub weekday: String,
    /// Day of the month, e.g. `16`.
    pub day: String,
    /// Month and day the way Windows is set to, e.g. `December 16`.
    pub month_day: String,
    /// Percentages.
    pub cpu: Option<u8>,
    pub ram: Option<u8>,
    pub gpu: Option<u8>,
    /// The last [`HISTORY`] of each, a second apart, the newest last.
    pub cpu_was: Vec<u8>,
    pub ram_was: Vec<u8>,
    pub gpu_was: Vec<u8>,
    /// How busy the busiest drive is.
    pub disk: Option<u8>,
    pub disk_was: Vec<u8>,
    /// Bytes a second, in and out, over the busiest network adapter.
    pub net: Option<(u64, u64)>,
    pub battery: Option<Battery>,
    pub media: Option<Playing>,
}

/// The computer's own battery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Battery {
    /// 0..=100.
    pub level: u8,
    /// Plugged in.
    pub charging: bool,
}

/// How many readings of a load are kept, for its graph.
pub const HISTORY: usize = 40;

/// How many readings of a load say whether it's over a level: a moment's peak isn't.
const LATELY: usize = 5;

/// Whether there are enough readings to go by for [`over`].
pub fn enough(was: &[u8]) -> bool {
    was.len() >= LATELY
}

/// Whether a load, going by its last readings, has been over `level` lately.
pub fn over(was: &[u8], level: u8) -> bool {
    let Some(at) = was.len().checked_sub(LATELY) else {
        return false;
    };
    let sum: usize = was[at..].iter().map(|&v| usize::from(v)).sum();
    sum > LATELY * usize::from(level)
}

/// Bytes a second as a number of at most four characters and its unit, e.g. `12.4` and `MB/s`.
pub fn rate(bytes: u64) -> (String, &'static str) {
    let mut v = bytes as f64 / 1000.0;
    let mut unit = "KB/s";
    for bigger in ["MB/s", "GB/s"] {
        // 999.5 would be written as 1000.
        if v < 999.5 {
            break;
        }
        v /= 1000.0;
        unit = bigger;
    }
    let text = if unit == "KB/s" || v >= 99.95 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    };
    (text, unit)
}

/// The minute of the day it is here.
pub fn minute() -> u16 {
    sys::minute()
}

/// Readings missed in a row that are passed over, as Windows' counters miss one when programs
/// start or end.
const MISSES: u8 = 3;

/// `now`, or `last` in its place while no more than [`MISSES`] in a row have been missed.
fn steady(now: Option<u8>, last: Option<u8>, missed: &mut u8) -> Option<u8> {
    if now.is_some() {
        *missed = 0;
        return now;
    }
    *missed = missed.saturating_add(1);
    last.filter(|_| *missed <= MISSES)
}

/// Add `now` to the readings of a load; one that stopped being read starts over.
fn remember(was: &mut Vec<u8>, now: Option<u8>) {
    match now {
        Some(v) => {
            if was.len() == HISTORY {
                was.remove(0);
            }
            was.push(v);
        }
        None => was.clear(),
    }
}

#[derive(Debug, Clone)]
pub struct Playing {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub cover: Option<Arc<RgbImage>>,
    /// Changes when the track (and so the cover) does.
    pub track: u64,
}

/// An app that takes longer than this to say what's playing hangs: nothing counts as playing
/// until it answers. A jump that couldn't be passed on for this long is forgotten.
const PATIENCE: Duration = Duration::from_secs(5);

const WANT_GPU: u8 = 1;
const WANT_MEDIA: u8 = 2;
const WANT_NET: u8 = 4;
const WANT_DISK: u8 = 8;

/// The background sampler. Dropping it stops the thread.
pub struct Sampler {
    shared: Arc<Mutex<Arc<Snapshot>>>,
    want: Arc<AtomicU8>,
    stop: Arc<AtomicBool>,
}

impl Sampler {
    pub fn start() -> Self {
        Self::start_with(|| {
            join_com();
            let mut media = sys::Media::default();
            move || media.sample()
        })
    }

    /// `media` makes, on the thread that asks, what finds out what's playing.
    fn start_with<S: FnMut() -> Option<Playing>>(
        media: impl FnOnce() -> S + Send + 'static,
    ) -> Self {
        let sampler = Self {
            shared: Arc::new(Mutex::new(Arc::new(Snapshot::default()))),
            want: Arc::new(AtomicU8::new(0)),
            stop: Arc::new(AtomicBool::new(false)),
        };
        let asked = Asked::default();
        let copies = || {
            (
                sampler.shared.clone(),
                sampler.want.clone(),
                sampler.stop.clone(),
                asked.clone(),
            )
        };
        let (s, w, st, a) = copies();
        let spawned = std::thread::Builder::new()
            .name("live".into())
            .spawn(move || run(s, w, st, a));
        if let Err(e) = spawned {
            log!("live readings unavailable: {e}");
        }
        let (s, w, st, a) = copies();
        let spawned = std::thread::Builder::new()
            .name("live media".into())
            .spawn(move || watch_media(&s, &w, &st, &a, media()));
        if let Err(e) = spawned {
            log!("what's playing is unavailable: {e}");
        }
        sampler
    }

    /// Which readings are on show. The performance counters and the media session are only asked
    /// for while something shows them.
    pub fn want(&self, shown: impl IntoIterator<Item = Live>) {
        let mut bits = 0;
        for l in shown {
            bits |= match l {
                Live::Gpu => WANT_GPU,
                Live::NowPlaying => WANT_MEDIA,
                Live::NetDown | Live::NetUp => WANT_NET,
                Live::Disk => WANT_DISK,
                _ => 0,
            };
        }
        self.want.store(bits, Ordering::Relaxed);
    }

    pub fn get(&self) -> Arc<Snapshot> {
        self.shared.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Ready this thread for asking other programs.
fn join_com() {
    #[cfg(windows)]
    unsafe {
        // Fine if this thread has joined an apartment already.
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
    }
}

/// Since when the app that's playing has been asked, while it hasn't answered.
type Asked = Arc<Mutex<Option<Instant>>>;

/// Whether an app asked at `asked` hangs.
fn hangs(asked: Option<Instant>, now: Instant) -> bool {
    asked.is_some_and(|t| now.saturating_duration_since(t) > PATIENCE)
}

/// Keep what's playing in `shared` up to date while it's wanted. `sample` asks the app that's
/// playing, and comes back when that answers.
fn watch_media(
    shared: &Mutex<Arc<Snapshot>>,
    want: &AtomicU8,
    stop: &AtomicBool,
    asked: &Mutex<Option<Instant>>,
    mut sample: impl FnMut() -> Option<Playing>,
) {
    let set = |at: Option<Instant>| *asked.lock().unwrap_or_else(|e| e.into_inner()) = at;
    // Soon after it's first wanted, then a second apart.
    let mut next = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if want.load(Ordering::Relaxed) & WANT_MEDIA != 0 && Instant::now() >= next {
            next = Instant::now() + Duration::from_millis(950);
            set(Some(Instant::now()));
            let now = sample();
            set(None);
            if let Ok(mut s) = shared.lock() {
                Arc::make_mut(&mut s).media = now;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn run(
    shared: Arc<Mutex<Arc<Snapshot>>>,
    want: Arc<AtomicU8>,
    stop: Arc<AtomicBool>,
    asked: Asked,
) {
    join_com();
    let mut cpu = sys::CpuLoad::default();
    let mut gpu: Option<sys::GpuLoad> = None;
    let (mut gpu_missed, mut disk_missed) = (0, 0);
    let mut net: Option<sys::Network> = None;
    let mut disk: Option<sys::DiskLoad> = None;
    let mut snap = Snapshot::default();
    // Soon after start-up the clock may read less than 10 s, and subtracting would panic.
    let mut last_slow = Instant::now()
        .checked_sub(Duration::from_secs(10))
        .unwrap_or_else(Instant::now);
    while !stop.load(Ordering::Relaxed) {
        let w = want.load(Ordering::Relaxed);
        (snap.time, snap.weekday, snap.day, snap.month_day) = sys::clock();
        if last_slow.elapsed() >= Duration::from_millis(950) {
            last_slow = Instant::now();
            snap.cpu = cpu.sample();
            snap.ram = sys::memory_load();
            snap.gpu = if w & WANT_GPU != 0 {
                let now = gpu.get_or_insert_with(sys::GpuLoad::open).sample();
                steady(now, snap.gpu, &mut gpu_missed)
            } else {
                gpu = None;
                None
            };
            snap.net = if w & WANT_NET != 0 {
                net.get_or_insert_with(sys::Network::open).sample()
            } else {
                net = None;
                None
            };
            snap.disk = if w & WANT_DISK != 0 {
                let now = disk.get_or_insert_with(sys::DiskLoad::open).sample();
                steady(now, snap.disk, &mut disk_missed)
            } else {
                disk = None;
                None
            };
            snap.battery = sys::battery();
            remember(&mut snap.disk_was, snap.disk);
            remember(&mut snap.cpu_was, snap.cpu);
            remember(&mut snap.ram_was, snap.ram);
            remember(&mut snap.gpu_was, snap.gpu);
        }
        let hung = hangs(
            *asked.lock().unwrap_or_else(|e| e.into_inner()),
            Instant::now(),
        );
        if let Ok(mut s) = shared.lock() {
            // Its own thread keeps this one, perhaps since it was wanted a moment ago.
            let wanted = want.load(Ordering::Relaxed) & WANT_MEDIA != 0;
            snap.media = s.media.clone().filter(|_| wanted && !hung);
            *s = Arc::new(snap.clone());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// The time, weekday, day and month-and-day in Windows time zone `zone` (its name in the
/// registry, e.g. `Tokyo Standard Time`), in the user's own formats. `None` for a zone
/// Windows doesn't know.
pub fn clock_in(zone: &str) -> Option<(String, String, String, String)> {
    sys::clock_in(zone)
}

/// The time zones Windows knows: their names and how Windows shows them, e.g.
/// `("Tokyo Standard Time", "(UTC+09:00) Osaka, Sapporo, Tokyo")`.
pub fn zones() -> Vec<(String, String)> {
    sys::zones()
}

/// Jump `secs` seconds forward (or back) in what's playing in the app that Windows' media
/// controls show. The app does it when it gets to it: nothing waits for that here.
pub fn seek(secs: i32) {
    type Jump = (i32, Instant);
    static TX: std::sync::OnceLock<Mutex<Sender<Jump>>> = std::sync::OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Jump>();
        let spawned = std::thread::Builder::new()
            .name("seek".into())
            .spawn(move || {
                join_com();
                while let Ok(first) = rx.recv() {
                    let waiting = std::iter::once(first).chain(rx.try_iter());
                    let secs = whole_jump(waiting, Instant::now());
                    if secs != 0
                        && let Err(e) = sys::seek(secs)
                    {
                        log!("seek: {e:#}");
                        crate::trouble::tell(crate::trouble::SEEK, format!("{e:#}"));
                    }
                }
            });
        if let Err(e) = spawned {
            log!("seeking is unavailable: {e}");
        }
        Mutex::new(tx)
    });
    let tx = tx.lock().unwrap_or_else(|e| e.into_inner());
    let _ = tx.send((secs, Instant::now()));
}

/// The one jump that those `waiting` make together. Those that waited for an app that hung are
/// left out: by now nobody expects them.
fn whole_jump(waiting: impl Iterator<Item = (i32, Instant)>, now: Instant) -> i32 {
    waiting
        .filter(|(_, at)| !hangs(Some(*at), now))
        .fold(0, |all, (secs, _)| all.saturating_add(secs))
}

/// macOS and Linux: the clock in the system's own language and formats; CPU and memory load on
/// Linux. The GPU, what's playing, and other time zones (whose names in configs are Windows')
/// are Windows-only for now.
#[cfg(unix)]
mod unix {
    use super::{Battery, Playing};

    /// Use the system's language and formats for times rather than C's: set once, before
    /// anything reads them.
    fn locale() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        // SAFETY: a valid C string; done once.
        ONCE.call_once(|| unsafe {
            libc::setlocale(libc::LC_TIME, c"".as_ptr());
        });
    }

    /// Whether the system shows a 12-hour clock.
    fn twelve_hours() -> bool {
        locale();
        // SAFETY: nl_langinfo returns a string the C library owns, read at once.
        unsafe {
            let p = libc::nl_langinfo(libc::T_FMT);
            if p.is_null() {
                return false;
            }
            let f = std::ffi::CStr::from_ptr(p).to_string_lossy();
            f.contains("%I") || f.contains("%l") || f.contains("%r")
        }
    }

    /// `format` (strftime's) for the local time now.
    fn format_now(format: &str) -> String {
        let Ok(format) = std::ffi::CString::new(format) else {
            return String::new();
        };
        locale();
        // SAFETY: time and localtime_r only write into the struct handed to them; strftime
        // writes at most `buf.len()` bytes and returns how many it wrote.
        unsafe {
            let now = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&now, &mut tm).is_null() {
                return String::new();
            }
            let mut buf = [0u8; 64];
            let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), format.as_ptr(), &tm);
            String::from_utf8_lossy(&buf[..n]).into_owned()
        }
    }

    /// (time, weekday, day, month and day).
    pub fn clock() -> (String, String, String, String) {
        let (_, _, day, ..) = crate::unix::local_time();
        let time = if twelve_hours() {
            format_now("%l:%M %p").trim().to_owned()
        } else {
            format_now("%H:%M")
        };
        (
            time,
            format_now("%a"),
            day.to_string(),
            format!("{} {day}", format_now("%B")),
        )
    }

    pub fn clock_in(_zone: &str) -> Option<(String, String, String, String)> {
        None
    }

    pub fn zones() -> Vec<(String, String)> {
        Vec::new()
    }

    /// Share of memory in use, from /proc/meminfo.
    #[cfg(not(target_os = "macos"))]
    pub fn memory_load() -> Option<u8> {
        let info = std::fs::read_to_string("/proc/meminfo").ok()?;
        let kb = |key: &str| -> Option<u64> {
            info.lines()
                .find_map(|l| l.strip_prefix(key))?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        };
        let (total, free) = (kb("MemTotal:")?, kb("MemAvailable:")?);
        (total > 0).then(|| (((total - free.min(total)) * 100 + total / 2) / total) as u8)
    }

    #[cfg(target_os = "macos")]
    pub fn memory_load() -> Option<u8> {
        None
    }

    pub fn minute() -> u16 {
        // SAFETY: time and localtime_r only write to what they're given.
        let tm = unsafe {
            let now = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            libc::localtime_r(&now, &mut tm);
            tm
        };
        (tm.tm_hour * 60 + tm.tm_min).clamp(0, 24 * 60 - 1) as u16
    }

    /// The first battery /sys knows (none on macOS, which has no /sys).
    pub fn battery() -> Option<Battery> {
        let all = std::fs::read_dir("/sys/class/power_supply").ok()?;
        all.flatten().find_map(|e| {
            let read = |what: &str| {
                let text = std::fs::read_to_string(e.path().join(what)).ok()?;
                Some(text.trim().to_owned())
            };
            // A mouse's or a headset's own battery is one of the "Device" scope.
            if read("type")? != "Battery" || read("scope").as_deref() == Some("Device") {
                return None;
            }
            Some(Battery {
                level: read("capacity")?.parse::<u8>().ok()?.min(100),
                charging: read("status")? != "Discharging",
            })
        })
    }

    /// How a counter that only goes up went since the last look, a second.
    #[derive(Default)]
    struct Went(
        Option<(
            std::time::Instant,
            std::collections::HashMap<String, Vec<u64>>,
        )>,
    );

    impl Went {
        /// For each name, how far each of its counts went a second.
        fn since(
            &mut self,
            now: std::collections::HashMap<String, Vec<u64>>,
        ) -> Option<Vec<Vec<f64>>> {
            let at = std::time::Instant::now();
            let (then, was) = self.0.replace((at, now.clone()))?;
            let secs = at.duration_since(then).as_secs_f64().max(0.001);
            Some(
                now.iter()
                    .filter_map(|(name, now)| {
                        let was = was.get(name)?;
                        let went = now.iter().zip(was);
                        Some(
                            went.map(|(n, w)| n.saturating_sub(*w) as f64 / secs)
                                .collect(),
                        )
                    })
                    .collect(),
            )
        }
    }

    /// What goes over the busiest network adapter, from /proc/net/dev.
    #[derive(Default)]
    pub struct Network(Went);

    impl Network {
        pub fn open() -> Self {
            Self::default()
        }

        pub fn sample(&mut self) -> Option<(u64, u64)> {
            let text = std::fs::read_to_string("/proc/net/dev").ok()?;
            let now = text
                .lines()
                .filter_map(|l| {
                    let (name, counts) = l.split_once(':')?;
                    let counts: Vec<u64> = counts
                        .split_whitespace()
                        .filter_map(|c| c.parse().ok())
                        .collect();
                    let name = name.trim();
                    (name != "lo")
                        .then(|| Some((name.to_owned(), vec![*counts.first()?, *counts.get(8)?])))?
                })
                .collect();
            let went = self.0.since(now)?;
            let most = |i: usize| went.iter().map(|w| w[i]).fold(0.0, f64::max) as u64;
            Some((most(0), most(1)))
        }
    }

    /// How busy the busiest drive is, from /sys/block.
    #[derive(Default)]
    pub struct DiskLoad(Went);

    impl DiskLoad {
        pub fn open() -> Self {
            Self::default()
        }

        pub fn sample(&mut self) -> Option<u8> {
            let now = std::fs::read_dir("/sys/block")
                .ok()?
                .flatten()
                .filter_map(|e| {
                    let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
                    // Milliseconds spent on reading and writing.
                    let busy = stat.split_whitespace().nth(9)?.parse().ok()?;
                    Some((e.file_name().to_string_lossy().into_owned(), vec![busy]))
                })
                .collect();
            let went = self.0.since(now)?;
            let most = went.iter().map(|w| w[0]).fold(0.0, f64::max);
            Some((most / 10.0).round().clamp(0.0, 100.0) as u8)
        }
    }

    /// Share of CPU time that wasn't idle since the last sample, from /proc/stat.
    #[derive(Default)]
    pub struct CpuLoad {
        last: Option<(u64, u64)>,
    }

    impl CpuLoad {
        #[cfg(not(target_os = "macos"))]
        pub fn sample(&mut self) -> Option<u8> {
            let stat = std::fs::read_to_string("/proc/stat").ok()?;
            let times: Vec<u64> = stat
                .lines()
                .next()?
                .split_whitespace()
                .skip(1)
                .filter_map(|v| v.parse().ok())
                .collect();
            // user nice system idle iowait irq softirq steal
            let total: u64 = times.iter().take(8).sum();
            let idle = times.get(3)? + times.get(4).unwrap_or(&0);
            let busy = total.saturating_sub(idle);
            let prev = self.last.replace((busy, total))?;
            let (db, dt) = (busy.saturating_sub(prev.0), total.saturating_sub(prev.1));
            (dt > 0).then(|| ((db * 100 + dt / 2) / dt).min(100) as u8)
        }

        #[cfg(target_os = "macos")]
        pub fn sample(&mut self) -> Option<u8> {
            None
        }
    }

    pub struct GpuLoad;

    impl GpuLoad {
        pub fn open() -> Self {
            GpuLoad
        }

        pub fn sample(&mut self) -> Option<u8> {
            None
        }
    }

    #[derive(Default)]
    pub struct Media {
        _nothing_yet: (),
    }

    impl Media {
        pub fn sample(&mut self) -> Option<Playing> {
            None
        }
    }

    pub fn seek(_secs: i32) -> anyhow::Result<()> {
        anyhow::bail!("seeking isn't available on this system yet")
    }
}

#[cfg(windows)]
mod win {
    use std::sync::Arc;

    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSessionManager as SessionManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    };
    use windows::Storage::Streams::DataReader;
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::Globalization::{
        GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, LOCALE_SMONTHDAY, TIME_NOSECONDS,
    };
    use windows::Win32::System::Performance::{
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
        PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
        PdhOpenQueryW,
    };
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows::Win32::System::Threading::GetSystemTimes;
    use windows::Win32::System::Time::{
        DYNAMIC_TIME_ZONE_INFORMATION, EnumDynamicTimeZoneInformation,
        SystemTimeToTzSpecificLocalTimeEx,
    };
    use windows::core::{PCWSTR, w};

    use super::{Battery, Playing};

    /// (time, weekday, day, month and day), in the user's own formats.
    pub fn clock() -> (String, String, String, String) {
        clock_at(None)
    }

    /// The same for time `at`, or now.
    fn clock_at(at: Option<&SYSTEMTIME>) -> (String, String, String, String) {
        let at = at.map(|t| t as *const SYSTEMTIME);
        let time = unsafe {
            let mut buf = [0u16; 64];
            let n = GetTimeFormatEx(
                PCWSTR::null(),
                TIME_NOSECONDS,
                at,
                PCWSTR::null(),
                Some(&mut buf),
            );
            text(&buf, n)
        };
        let date = |picture: PCWSTR| unsafe {
            let mut buf = [0u16; 64];
            let n = GetDateFormatEx(
                PCWSTR::null(),
                Default::default(),
                at,
                picture,
                Some(&mut buf),
                PCWSTR::null(),
            );
            text(&buf, n)
        };
        let weekday = date(w!("ddd"));
        let day = date(w!("d"));
        // The pattern asked for by name: some builds of Windows 11 refuse DATE_MONTHDAY.
        let mut pattern = [0u16; 81];
        let month_day = match unsafe {
            GetLocaleInfoEx(PCWSTR::null(), LOCALE_SMONTHDAY, Some(&mut pattern))
        } {
            0 => date(w!("MMMM d")),
            _ => date(PCWSTR(pattern.as_ptr())),
        };
        (time, weekday, day, month_day)
    }

    fn zone(key: &str) -> Option<DYNAMIC_TIME_ZONE_INFORMATION> {
        (0..).map_while(nth_zone).find(|z| {
            String::from_utf16_lossy(until_nul(&z.TimeZoneKeyName)).eq_ignore_ascii_case(key.trim())
        })
    }

    fn nth_zone(i: u32) -> Option<DYNAMIC_TIME_ZONE_INFORMATION> {
        let mut z = DYNAMIC_TIME_ZONE_INFORMATION::default();
        (unsafe { EnumDynamicTimeZoneInformation(i, &mut z) } == 0).then_some(z)
    }

    fn until_nul(s: &[u16]) -> &[u16] {
        &s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())]
    }

    pub fn clock_in(key: &str) -> Option<(String, String, String, String)> {
        thread_local! {
            static FOUND: std::cell::RefCell<Vec<(String, DYNAMIC_TIME_ZONE_INFORMATION)>> =
                const { std::cell::RefCell::new(Vec::new()) };
        }
        let z = FOUND.with_borrow_mut(|found| {
            if let Some((_, z)) = found.iter().find(|(k, _)| k == key) {
                return Some(*z);
            }
            let z = zone(key)?;
            found.push((key.to_owned(), z));
            Some(z)
        })?;
        let mut local = SYSTEMTIME::default();
        unsafe {
            let utc = GetSystemTime();
            SystemTimeToTzSpecificLocalTimeEx(Some(&z), &utc, &mut local).ok()?;
        }
        Some(clock_at(Some(&local)))
    }

    pub fn zones() -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = (0..)
            .map_while(nth_zone)
            .map(|z| {
                let key = String::from_utf16_lossy(until_nul(&z.TimeZoneKeyName));
                let shown = display(&key).unwrap_or_else(|| key.clone());
                (key, shown)
            })
            .collect();
        out.sort_by(|a, b| offset(&a.1).cmp(&offset(&b.1)).then(a.1.cmp(&b.1)));
        out
    }

    /// `(UTC+05:30) Chennai` → minutes east of UTC, for sorting.
    fn offset(shown: &str) -> i32 {
        let s = shown.trim_start_matches("(UTC");
        let sign = if s.starts_with('-') { -1 } else { 1 };
        let s = s.trim_start_matches(['+', '-']);
        let h: i32 = s.get(0..2).and_then(|x| x.parse().ok()).unwrap_or(0);
        let m: i32 = s.get(3..5).and_then(|x| x.parse().ok()).unwrap_or(0);
        sign * (h * 60 + m)
    }

    /// How Windows shows a time zone, from the registry.
    fn display(key: &str) -> Option<String> {
        use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
        let path = windows::core::HSTRING::from(format!(
            r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Time Zones\{key}"
        ));
        let mut buf = [0u16; 256];
        let mut len = (buf.len() * 2) as u32;
        let r = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                &path,
                w!("Display"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            )
        };
        r.is_ok()
            .then(|| String::from_utf16_lossy(until_nul(&buf)))
            .filter(|s| !s.is_empty())
    }

    /// `n` counts the closing NUL; 0 means it failed.
    fn text(buf: &[u16], n: i32) -> String {
        let n = (n.max(1) as usize - 1).min(buf.len());
        String::from_utf16_lossy(&buf[..n])
    }

    pub fn memory_load() -> Option<u8> {
        let mut m = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        unsafe { GlobalMemoryStatusEx(&mut m).ok()? };
        Some(m.dwMemoryLoad.min(100) as u8)
    }

    /// Share of CPU time that wasn't idle since the last sample.
    #[derive(Default)]
    pub struct CpuLoad {
        last: Option<(u64, u64)>,
    }

    impl CpuLoad {
        pub fn sample(&mut self) -> Option<u8> {
            let (mut idle, mut kernel, mut user) = Default::default();
            unsafe {
                GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()?;
            }
            let t = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
            // Kernel time includes idle time.
            let (busy, total) = (t(kernel) + t(user) - t(idle), t(kernel) + t(user));
            let prev = self.last.replace((busy, total))?;
            let (db, dt) = (busy.saturating_sub(prev.0), total.saturating_sub(prev.1));
            (dt > 0).then(|| ((db * 100 + dt / 2) / dt).min(100) as u8)
        }
    }

    pub fn minute() -> u16 {
        let t = unsafe { GetLocalTime() };
        t.wHour * 60 + t.wMinute
    }

    pub fn battery() -> Option<Battery> {
        let mut s = SYSTEM_POWER_STATUS::default();
        unsafe { GetSystemPowerStatus(&mut s).ok()? };
        // 128: there's no battery. 255: it isn't known.
        (s.BatteryFlag & 128 == 0 && s.BatteryLifePercent <= 100).then_some(Battery {
            level: s.BatteryLifePercent,
            charging: s.ACLineStatus == 1,
        })
    }

    /// Performance counters that each stand for many things of a kind, as Task Manager reads
    /// them.
    struct Counters {
        query: PDH_HQUERY,
        counters: Vec<PDH_HCOUNTER>,
        ok: bool,
    }

    impl Counters {
        fn open(paths: &[PCWSTR]) -> Self {
            let mut c = Self {
                query: PDH_HQUERY::default(),
                counters: vec![PDH_HCOUNTER::default(); paths.len()],
                ok: false,
            };
            unsafe {
                c.ok = PdhOpenQueryW(PCWSTR::null(), 0, &mut c.query) == 0
                    && paths
                        .iter()
                        .zip(&mut c.counters)
                        .all(|(p, at)| PdhAddEnglishCounterW(c.query, *p, 0, at) == 0)
                    && PdhCollectQueryData(c.query) == 0;
            }
            c
        }

        /// Take new readings.
        fn collect(&mut self) -> Option<()> {
            (self.ok && unsafe { PdhCollectQueryData(self.query) } == 0).then_some(())
        }

        /// The names and readings of what counter `i` counts, as of the last [`Self::collect`].
        fn read(&self, i: usize) -> Option<Vec<(String, f64)>> {
            unsafe {
                let counter = self.counters[i];
                let (mut size, mut count) = (0u32, 0u32);
                let r = PdhGetFormattedCounterArrayW(
                    counter,
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    None,
                );
                if r != PDH_MORE_DATA || size == 0 {
                    return Some(Vec::new());
                }
                // The buffer holds the items followed by their names.
                let item = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
                let mut buf = vec![0u64; (size as usize).div_ceil(8)];
                let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
                if PdhGetFormattedCounterArrayW(
                    counter,
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    Some(items),
                ) != 0
                {
                    return None;
                }
                debug_assert!(count as usize * item <= size as usize);
                Some(
                    (0..count as usize)
                        .map(|i| {
                            let it = &*items.add(i);
                            let name = it.szName.to_string().unwrap_or_default();
                            (name, it.FmtValue.Anonymous.doubleValue)
                        })
                        .collect(),
                )
            }
        }
    }

    impl Drop for Counters {
        fn drop(&mut self) {
            unsafe {
                let _ = PdhCloseQuery(self.query);
            }
        }
    }

    /// Load of the graphics card's 3D engines.
    pub struct GpuLoad(Counters);

    impl GpuLoad {
        pub fn open() -> Self {
            Self(Counters::open(&[w!(
                r"\GPU Engine(*engtype_3D)\Utilization Percentage"
            )]))
        }

        pub fn sample(&mut self) -> Option<u8> {
            self.0.collect()?;
            // One instance per process and engine: add up each engine's share.
            let mut engines: Vec<(String, f64)> = Vec::new();
            for (name, v) in self.0.read(0)? {
                let engine = name
                    .split('_')
                    .skip_while(|p| *p != "luid")
                    .take(7)
                    .collect::<Vec<_>>()
                    .join("_");
                match engines.iter_mut().find(|(e, _)| *e == engine) {
                    Some((_, sum)) => *sum += v,
                    None => engines.push((engine, v)),
                }
            }
            let busiest = engines.iter().map(|(_, v)| *v).fold(0.0, f64::max);
            Some(busiest.round().clamp(0.0, 100.0) as u8)
        }
    }

    /// What goes over the busiest network adapter. Not of all of them together: what goes
    /// through a VPN or a virtual switch is counted on the real one again.
    pub struct Network(Counters);

    impl Network {
        pub fn open() -> Self {
            Self(Counters::open(&[
                w!(r"\Network Interface(*)\Bytes Received/sec"),
                w!(r"\Network Interface(*)\Bytes Sent/sec"),
            ]))
        }

        pub fn sample(&mut self) -> Option<(u64, u64)> {
            self.0.collect()?;
            let most = |all: Vec<(String, f64)>| all.iter().map(|(_, v)| *v).fold(0.0, f64::max);
            Some((most(self.0.read(0)?) as u64, most(self.0.read(1)?) as u64))
        }
    }

    /// How busy the busiest drive is: the share of time it wasn't idle, as in Task Manager.
    pub struct DiskLoad(Counters);

    impl DiskLoad {
        pub fn open() -> Self {
            Self(Counters::open(&[w!(r"\PhysicalDisk(*)\% Idle Time")]))
        }

        pub fn sample(&mut self) -> Option<u8> {
            self.0.collect()?;
            let all = self.0.read(0)?;
            let idle = all
                .iter()
                .filter(|(name, _)| name != "_Total")
                .map(|(_, v)| *v)
                .reduce(f64::min)?;
            Some((100.0 - idle).round().clamp(0.0, 100.0) as u8)
        }
    }

    /// The media session Windows shows in its volume flyout.
    #[derive(Default)]
    pub struct Media {
        manager: Option<SessionManager>,
        last: Option<Playing>,
        track: u64,
    }

    /// As much of a title as a key or the dial could ever show: a web page can give any length,
    /// and all of it would be measured each time it's drawn.
    fn cut(s: &str) -> String {
        s.chars().take(200).collect()
    }

    impl Media {
        pub fn sample(&mut self) -> Option<Playing> {
            if self.manager.is_none() {
                self.manager = SessionManager::RequestAsync().and_then(|op| op.join()).ok();
            }
            let session = self.manager.as_ref()?.GetCurrentSession().ok()?;
            let props = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
            let title = props
                .Title()
                .map(|s| cut(&s.to_string_lossy()))
                .unwrap_or_default();
            let artist = props
                .Artist()
                .map(|s| cut(&s.to_string_lossy()))
                .unwrap_or_default();
            let playing = session
                .GetPlaybackInfo()
                .and_then(|i| i.PlaybackStatus())
                .is_ok_and(|s| s == Status::Playing);
            if title.is_empty() && artist.is_empty() {
                self.last = None;
                return None;
            }
            let same = self
                .last
                .as_ref()
                .is_some_and(|l| l.title == title && l.artist == artist);
            let art = if same {
                self.last.as_ref().and_then(|l| l.cover.clone())
            } else {
                self.track += 1;
                cover(&props).map(Arc::new)
            };
            // Some players hand the cover over a moment after the title.
            let art = match art {
                None if same => cover(&props).map(Arc::new),
                c => c,
            };
            let p = Playing {
                title,
                artist,
                playing,
                cover: art,
                track: self.track,
            };
            self.last = Some(p.clone());
            Some(p)
        }
    }

    pub fn seek(secs: i32) -> anyhow::Result<()> {
        use anyhow::Context;
        let session = SessionManager::RequestAsync()
            .and_then(|op| op.join())
            .and_then(|m| m.GetCurrentSession())
            .ok()
            .context("nothing is playing")?;
        let info = session.GetPlaybackInfo()?;
        if !info
            .Controls()
            .and_then(|c| c.IsPlaybackPositionEnabled())
            .unwrap_or(false)
        {
            anyhow::bail!("the app that's playing doesn't let others seek");
        }
        let line = session.GetTimelineProperties()?;
        let mut at = line.Position()?.duration;
        // The position is as of the last time the app said; it has played on since.
        if info.PlaybackStatus()? == Status::Playing {
            let then = line.LastUpdatedTime()?.universal_time;
            let now =
                unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
            let now = ((u64::from(now.dwHighDateTime) << 32) | u64::from(now.dwLowDateTime)) as i64;
            if now > then {
                at += now - then;
            }
        }
        let (start, end) = (line.StartTime()?.duration, line.EndTime()?.duration);
        let to = (at + i64::from(secs) * 10_000_000).clamp(start, end.max(start));
        if !session.TryChangePlaybackPositionAsync(to)?.join()? {
            anyhow::bail!("the app that's playing didn't seek");
        }
        Ok(())
    }

    fn cover(
        props: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
    ) -> Option<image::RgbImage> {
        let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
        let size = u32::try_from(stream.Size().ok()?).ok()?;
        if size == 0 || size > 16 << 20 {
            return None;
        }
        let reader = DataReader::CreateDataReader(&stream).ok()?;
        reader.LoadAsync(size).ok()?.join().ok()?;
        let mut bytes = vec![0u8; size as usize];
        reader.ReadBytes(&mut bytes).ok()?;
        misterhub_device::imaging::decode(&bytes)
            .ok()
            .map(|i| i.to_rgb8())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missed_reading_does_not_wipe_a_graph() {
        let (mut last, mut was, mut missed) = (None, Vec::new(), 0);
        for now in [Some(10), Some(20), None, Some(30), None, None, None] {
            last = steady(now, last, &mut missed);
            remember(&mut was, last);
        }
        assert_eq!(was, [10, 20, 20, 30, 30, 30, 30]);
        // Gone for good: it starts over.
        last = steady(None, last, &mut missed);
        remember(&mut was, last);
        assert_eq!((last, was), (None, vec![]));
    }

    #[test]
    fn a_media_app_that_hangs_holds_up_nothing_else() {
        let song = Playing {
            title: "Song".into(),
            artist: String::new(),
            playing: true,
            cover: None,
            track: 1,
        };
        // It answers once, and then not until the test ends.
        let (_end, ended) = std::sync::mpsc::channel::<()>();
        let mut first = Some(song);
        let sampler = Sampler::start_with(move || {
            move || {
                first.take().or_else(|| {
                    let _ = ended.recv();
                    None
                })
            }
        });
        sampler.want([Live::NowPlaying]);
        let until = |what: &str, holds: &dyn Fn(&Snapshot) -> bool| {
            let since = Instant::now();
            while !holds(&sampler.get()) {
                assert!(since.elapsed() < Duration::from_secs(10), "{what}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        until("a song", &|s| {
            s.media.as_ref().is_some_and(|m| m.title == "Song")
        });
        std::thread::sleep(Duration::from_millis(1000));
        // It hangs by now. The clock is still read, and what was playing still stands.
        if let Ok(mut s) = sampler.shared.lock() {
            Arc::make_mut(&mut s).time.clear();
        }
        until("the time", &|s| !s.time.is_empty());
        assert!(sampler.get().media.is_some());
        // Not shown any more, it goes at once.
        sampler.want([]);
        until("nothing", &|s| s.media.is_none());
    }

    #[test]
    fn an_app_hangs_once_patience_runs_out() {
        let t0 = Instant::now();
        assert!(!hangs(None, t0));
        assert!(!hangs(Some(t0), t0 + PATIENCE));
        assert!(hangs(Some(t0), t0 + PATIENCE + Duration::from_millis(1)));
    }

    #[test]
    fn a_load_is_over_a_level_once_it_has_been_a_while() {
        assert!(!over(&[], 0));
        assert!(!over(&[100; 4], 80));
        assert!(over(&[81; 5], 80));
        assert!(!over(&[80; 5], 80));
        // One quiet second doesn't end it, nor does one busy one start it.
        assert!(over(&[95, 95, 30, 95, 95], 80));
        assert!(!over(&[10, 10, 100, 10, 10], 80));
        assert!(!over(&[99, 99, 99, 99, 99, 1, 1, 1, 1, 1], 80));
    }

    #[test]
    fn rates_fit_a_key() {
        let text = |b| {
            let (v, unit) = rate(b);
            format!("{v} {unit}")
        };
        assert_eq!(text(0), "0 KB/s");
        assert_eq!(text(340_400), "340 KB/s");
        assert_eq!(text(999_400), "999 KB/s");
        assert_eq!(text(999_600), "1.0 MB/s");
        assert_eq!(text(12_440_000), "12.4 MB/s");
        assert_eq!(text(99_960_000), "100 MB/s");
        assert_eq!(text(1_250_000_000), "1.2 GB/s");
    }

    #[cfg(windows)]
    #[test]
    fn windows_counts_disks_and_networks() {
        // The counters need two looks. They're read, whatever they say.
        let (mut disk, mut net) = (win::DiskLoad::open(), win::Network::open());
        std::thread::sleep(Duration::from_millis(1100));
        assert!(disk.sample().is_some_and(|d| d <= 100));
        assert!(net.sample().is_some());
        assert!(minute() < 24 * 60);
    }

    #[test]
    fn jumps_that_wait_become_one() {
        let t0 = Instant::now();
        let now = t0 + PATIENCE + Duration::from_secs(1);
        let jumps = [(10, now), (10, now), (-5, now)];
        assert_eq!(whole_jump(jumps.into_iter(), now), 15);
        // One from before the app hung is left out.
        assert_eq!(whole_jump([(30, t0), (10, now)].into_iter(), now), 10);
        assert_eq!(whole_jump([(30, t0)].into_iter(), now), 0);
    }

    #[cfg(windows)]
    #[test]
    fn time_zones_come_from_windows() {
        let zones = zones();
        assert!(zones.len() > 50, "{zones:?}");
        assert!(
            zones
                .iter()
                .any(|(k, shown)| k == "Tokyo Standard Time" && shown.contains("Tokyo"))
        );
        let (time, ..) = clock_in("tokyo standard time").unwrap();
        assert!(!time.is_empty());
        assert!(clock_in("Nowhere Standard Time").is_none());
    }
}
