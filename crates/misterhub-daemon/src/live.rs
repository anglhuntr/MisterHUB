//! Live readings for keys and the dial: the time, CPU, memory and GPU load, and what's playing.
//!
//! A background thread takes them twice a second, so a slow answer (the media session, the GPU
//! counters) never holds up the deck. Volumes are read by the service itself, where the
//! actions that change them run, so they show at once.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use image::RgbImage;

use crate::config::Live;
use crate::log;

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
    pub media: Option<Playing>,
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

const WANT_GPU: u8 = 1;
const WANT_MEDIA: u8 = 2;

/// The background sampler. Dropping it stops the thread.
pub struct Sampler {
    shared: Arc<Mutex<Arc<Snapshot>>>,
    want: Arc<AtomicU8>,
    stop: Arc<AtomicBool>,
}

impl Sampler {
    pub fn start() -> Self {
        let shared = Arc::new(Mutex::new(Arc::new(Snapshot::default())));
        let want = Arc::new(AtomicU8::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, w, st) = (shared.clone(), want.clone(), stop.clone());
        let spawned = std::thread::Builder::new()
            .name("live".into())
            .spawn(move || run(s, w, st));
        if let Err(e) = spawned {
            log!("live readings unavailable: {e}");
        }
        Self { shared, want, stop }
    }

    /// Which readings are on show. The GPU counters and the media session are only asked for
    /// while something shows them.
    pub fn want(&self, shown: impl IntoIterator<Item = Live>) {
        let mut bits = 0;
        for l in shown {
            bits |= match l {
                Live::Gpu => WANT_GPU,
                Live::NowPlaying => WANT_MEDIA,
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

fn run(shared: Arc<Mutex<Arc<Snapshot>>>, want: Arc<AtomicU8>, stop: Arc<AtomicBool>) {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
    }
    let mut cpu = win::CpuLoad::default();
    let mut gpu: Option<win::GpuLoad> = None;
    let mut media = win::Media::default();
    let mut snap = Snapshot::default();
    let mut last_slow = Instant::now() - Duration::from_secs(10);
    while !stop.load(Ordering::Relaxed) {
        let w = want.load(Ordering::Relaxed);
        (snap.time, snap.weekday, snap.day, snap.month_day) = win::clock();
        if last_slow.elapsed() >= Duration::from_millis(950) {
            last_slow = Instant::now();
            snap.cpu = cpu.sample();
            snap.ram = win::memory_load();
            snap.gpu = if w & WANT_GPU != 0 {
                gpu.get_or_insert_with(win::GpuLoad::open).sample()
            } else {
                gpu = None;
                None
            };
            snap.media = if w & WANT_MEDIA != 0 {
                media.sample()
            } else {
                None
            };
        }
        if let Ok(mut s) = shared.lock() {
            *s = Arc::new(snap.clone());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Jump `secs` seconds forward (or back) in what's playing in the app that Windows' media
/// controls show.
pub fn seek(secs: i32) -> anyhow::Result<()> {
    unsafe {
        // Fine if this thread has joined an apartment already.
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_MULTITHREADED,
        );
    }
    win::seek(secs)
}

mod win {
    use std::sync::Arc;

    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSessionManager as SessionManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    };
    use windows::Storage::Streams::DataReader;
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::Globalization::{
        DATE_MONTHDAY, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS,
    };
    use windows::Win32::System::Performance::{
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
        PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
        PdhOpenQueryW,
    };
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows::Win32::System::Threading::GetSystemTimes;
    use windows::core::{PCWSTR, w};

    use super::Playing;

    /// (time, weekday, day, month and day), in the user's own formats.
    pub fn clock() -> (String, String, String, String) {
        let time = unsafe {
            let mut buf = [0u16; 64];
            let n = GetTimeFormatEx(
                PCWSTR::null(),
                TIME_NOSECONDS,
                None,
                PCWSTR::null(),
                Some(&mut buf),
            );
            text(&buf, n)
        };
        let date = |flags, picture: PCWSTR| unsafe {
            let mut buf = [0u16; 64];
            let n = GetDateFormatEx(
                PCWSTR::null(),
                flags,
                None,
                picture,
                Some(&mut buf),
                PCWSTR::null(),
            );
            text(&buf, n)
        };
        let weekday = date(Default::default(), w!("ddd"));
        let day = date(Default::default(), w!("d"));
        let month_day = date(DATE_MONTHDAY, PCWSTR::null());
        (time, weekday, day, month_day)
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

    /// Load of the graphics card's 3D engines, from the counters Task Manager reads.
    pub struct GpuLoad {
        query: PDH_HQUERY,
        counter: PDH_HCOUNTER,
        ok: bool,
    }

    impl GpuLoad {
        pub fn open() -> Self {
            let mut g = Self {
                query: PDH_HQUERY::default(),
                counter: PDH_HCOUNTER::default(),
                ok: false,
            };
            unsafe {
                g.ok = PdhOpenQueryW(PCWSTR::null(), 0, &mut g.query) == 0
                    && PdhAddEnglishCounterW(
                        g.query,
                        w!(r"\GPU Engine(*engtype_3D)\Utilization Percentage"),
                        0,
                        &mut g.counter,
                    ) == 0
                    && PdhCollectQueryData(g.query) == 0;
            }
            g
        }

        pub fn sample(&mut self) -> Option<u8> {
            if !self.ok {
                return None;
            }
            unsafe {
                if PdhCollectQueryData(self.query) != 0 {
                    return None;
                }
                let (mut size, mut count) = (0u32, 0u32);
                let r = PdhGetFormattedCounterArrayW(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    None,
                );
                if r != PDH_MORE_DATA || size == 0 {
                    return Some(0);
                }
                // The buffer holds the items followed by their names.
                let item = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
                let mut buf = vec![0u64; (size as usize).div_ceil(8)];
                let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
                if PdhGetFormattedCounterArrayW(
                    self.counter,
                    PDH_FMT_DOUBLE,
                    &mut size,
                    &mut count,
                    Some(items),
                ) != 0
                {
                    return None;
                }
                debug_assert!(count as usize * item <= size as usize);
                // One instance per process and engine: add up each engine's share.
                let mut engines: Vec<(String, f64)> = Vec::new();
                for i in 0..count as usize {
                    let it = &*items.add(i);
                    let name = it.szName.to_string().unwrap_or_default();
                    let engine = name
                        .split('_')
                        .skip_while(|p| *p != "luid")
                        .take(7)
                        .collect::<Vec<_>>()
                        .join("_");
                    let v = it.FmtValue.Anonymous.doubleValue;
                    match engines.iter_mut().find(|(e, _)| *e == engine) {
                        Some((_, sum)) => *sum += v,
                        None => engines.push((engine, v)),
                    }
                }
                let busiest = engines.iter().map(|(_, v)| *v).fold(0.0, f64::max);
                Some(busiest.round().clamp(0.0, 100.0) as u8)
            }
        }
    }

    impl Drop for GpuLoad {
        fn drop(&mut self) {
            unsafe {
                let _ = PdhCloseQuery(self.query);
            }
        }
    }

    /// The media session Windows shows in its volume flyout.
    #[derive(Default)]
    pub struct Media {
        manager: Option<SessionManager>,
        last: Option<Playing>,
        track: u64,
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
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            let artist = props
                .Artist()
                .map(|s| s.to_string_lossy())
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
        image::load_from_memory(&bytes).ok().map(|i| i.to_rgb8())
    }
}
