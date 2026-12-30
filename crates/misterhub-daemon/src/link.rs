//! A connection to another program on this computer (Streamlabs Desktop, Discord), kept by a
//! thread of its own: it sends what keys ask for, follows what's on there, and comes back by
//! itself when that program is closed and opened again.

use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use crate::log;
use crate::trouble;

/// The program understood and said no: it's worth a line in the log, but the connection stands.
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

pub trait Link: Sized + 'static {
    /// Something a key or a fader asks for.
    type Do: Send + 'static;
    const NAME: &'static str;

    /// Connect to `to`, from the config.
    fn connect(to: &str) -> anyhow::Result<Self>;
    fn perform(&mut self, what: &Self::Do) -> anyhow::Result<()>;
    /// Take in whatever has been sent, without waiting for more.
    fn pump(&mut self) -> anyhow::Result<()>;
    /// There's no connection (any more): nothing is on.
    fn lost();
    /// Whether `new` makes `old`, just before it, pointless.
    fn replaces(_new: &Self::Do, _old: &Self::Do) -> bool {
        false
    }
}

enum Cmd<D> {
    /// What to connect to, or `None` to let go of it.
    To(Option<String>),
    Do(D),
}

/// Keeps one [`Link`]. Its thread starts when the program is first turned on.
pub struct Keeper<L: Link>(Mutex<Option<Sender<Cmd<L::Do>>>>);

impl<L: Link> Keeper<L> {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// Follow the program at `to`, or stop (`None`).
    pub fn watch(&self, to: Option<&str>) {
        let mut tx = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if tx.is_none() && to.is_some() {
            let (new, rx) = channel();
            let started = std::thread::Builder::new()
                .name(L::NAME.to_lowercase())
                .spawn(move || run::<L>(rx));
            match started {
                Ok(_) => *tx = Some(new),
                Err(e) => log!("{}: starting its thread: {e}", L::NAME),
            }
        }
        if let Some(tx) = &*tx {
            let _ = tx.send(Cmd::To(to.map(str::to_owned)));
        }
    }

    pub fn act(&self, what: L::Do) {
        match &*self.0.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(tx) => {
                let _ = tx.send(Cmd::Do(what));
            }
            None => off::<L>(),
        }
    }
}

fn off<L: Link>() {
    let why = "it isn't turned on: do that in Settings › Connections";
    log!("{}: {why}", L::NAME);
    trouble::tell(L::NAME, why);
}

/// How long until the next try after one that failed: longer after a refusal, which trying
/// again soon won't change.
const RETRY: Duration = Duration::from_secs(5);
const RETRY_REFUSED: Duration = Duration::from_secs(60);
/// A key pressed meanwhile tries at once, but not over and over.
const RETRY_KEY: Duration = Duration::from_millis(500);

fn run<L: Link>(rx: Receiver<Cmd<L::Do>>) {
    let mut to: Option<String> = None;
    let mut link: Option<L> = None;
    let mut tried: Option<(Instant, Duration)> = None;
    let mut queued: Vec<L::Do> = Vec::new();
    // What was last said about there being no connection.
    let mut said = String::new();
    loop {
        let wait = Duration::from_millis(if link.is_some() { 30 } else { 500 });
        let mut next = match rx.recv_timeout(wait) {
            Ok(c) => Some(c),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        while let Some(c) = next {
            match c {
                Cmd::To(t) if t != to => {
                    to = t;
                    link = None;
                    tried = None;
                    said.clear();
                    queued.clear();
                    L::lost();
                }
                Cmd::To(_) => {}
                Cmd::Do(d) => {
                    if queued.last().is_some_and(|old| L::replaces(&d, old)) {
                        queued.pop();
                    }
                    queued.push(d);
                }
            }
            next = rx.try_recv().ok();
        }
        let Some(at) = &to else {
            if !queued.is_empty() {
                queued.clear();
                off::<L>();
            }
            continue;
        };
        if link.is_none() {
            let due = tried.is_none_or(|(when, wait)| {
                let wait = if queued.is_empty() { wait } else { RETRY_KEY };
                when.elapsed() >= wait
            });
            if due {
                match L::connect(at) {
                    Ok(l) => {
                        log!("{}: connected", L::NAME);
                        said.clear();
                        link = Some(l);
                    }
                    Err(e) => {
                        let wait = if e.is::<Refused>() {
                            RETRY_REFUSED
                        } else {
                            RETRY
                        };
                        tried = Some((Instant::now(), wait));
                        let why = format!("{e:#}");
                        if !queued.is_empty() {
                            trouble::tell(L::NAME, why.clone());
                        }
                        // Its not being open is only news to someone pressing a key for it.
                        if (!queued.is_empty() || e.is::<Refused>()) && why != said {
                            log!("{}: {why}", L::NAME);
                            said = why;
                        }
                        // A press isn't kept for whenever the program opens.
                        queued.clear();
                    }
                }
            }
        }
        let Some(l) = link.as_mut() else { continue };
        let mut ok = Ok(());
        for d in queued.drain(..) {
            match l.perform(&d) {
                Err(e) if e.is::<Refused>() => {
                    log!("{}: {e:#}", L::NAME);
                    trouble::tell(L::NAME, format!("{e:#}"));
                }
                Err(e) => {
                    trouble::tell(L::NAME, format!("{e:#}"));
                    ok = Err(e);
                    break;
                }
                Ok(()) => {}
            }
        }
        if let Err(e) = ok.and_then(|()| l.pump()) {
            log!("{}: connection closed ({e:#})", L::NAME);
            link = None;
            tried = Some((Instant::now(), RETRY));
            L::lost();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DONE: Mutex<Vec<i32>> = Mutex::new(Vec::new());
    static CONNECTED: AtomicUsize = AtomicUsize::new(0);

    struct Pretend;

    impl Link for Pretend {
        type Do = i32;
        const NAME: &'static str = "Pretend";
        fn connect(to: &str) -> anyhow::Result<Self> {
            assert_eq!(to, "here");
            CONNECTED.fetch_add(1, Ordering::SeqCst);
            Ok(Self)
        }
        fn perform(&mut self, what: &i32) -> anyhow::Result<()> {
            DONE.lock().unwrap().push(*what);
            match what {
                0 => Err(Refused("no".into()).into()),
                -1 => anyhow::bail!("gone"),
                _ => Ok(()),
            }
        }
        fn pump(&mut self) -> anyhow::Result<()> {
            Ok(())
        }
        fn lost() {}
    }

    #[test]
    fn a_refusal_keeps_the_connection_and_a_break_makes_a_new_one() {
        static KEEPER: Keeper<Pretend> = Keeper::new();
        // Not turned on: nothing happens.
        KEEPER.act(9);
        KEEPER.watch(Some("here"));
        for (n, connected) in [(0, 1), (1, 1), (-1, 1), (2, 2)] {
            // What breaks the connection takes effect before the next.
            std::thread::sleep(Duration::from_millis(600));
            KEEPER.act(n);
            let until = Instant::now() + Duration::from_secs(5);
            while DONE.lock().unwrap().last() != Some(&n) {
                assert!(Instant::now() < until, "{n} wasn't done");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(CONNECTED.load(Ordering::SeqCst), connected, "at {n}");
        }
        assert_eq!(*DONE.lock().unwrap(), [0, 1, -1, 2]);
    }
}
