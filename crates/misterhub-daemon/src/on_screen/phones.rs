//! Which phones may show the hub, and how one is let in.
//!
//! Settings makes an invitation: a random key, shown as a QR code holding the page's address
//! with the key after a `#`, which browsers never send. The page proves it has the key by
//! answering a random number with an HMAC of it, so the key itself never crosses the network.
//! The number is really two, one from each side, and the keys that seal the rest of what's said
//! come from the same two ([`super::seal`]).
//! An invitation is good once and for ten minutes: the phone and MisterHUB each work out the
//! phone's own key from it, which is what the phone uses from then on.
//!
//! The keys are kept with the other secrets ([`crate::secrets`]).

use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::api::{random_hex, same};
use crate::secrets;

/// How long an invitation is good for, in seconds.
pub const GOOD_FOR: u64 = 10 * 60;

/// The most phones there can be.
const MOST: usize = 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Phone {
    pub id: String,
    key: String,
    pub name: String,
    /// Seconds since 1970: when it was let in, and when it last connected.
    pub added: u64,
    pub seen: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Invite {
    key: String,
    until: u64,
    /// The phone it let in, which hasn't said anything since: the connection may have dropped
    /// before it knew it was in, and then it can only try the invitation again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    used: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Book {
    #[serde(default)]
    pub phones: Vec<Phone>,
    invite: Option<Invite>,
}

/// A phone that proved who it is.
#[derive(Debug, PartialEq)]
pub struct Known {
    pub id: String,
    pub name: String,
    /// It used an invitation, so it's new.
    pub new: bool,
    /// The key it proved it has.
    pub key: String,
}

/// What the page signs for `nonce`.
pub fn proof(key: &str, nonce: &str) -> String {
    hmac(key, &format!("MisterHUB page {nonce}"))
}

/// The keys that seal one connection: to the page, and from it. `nonce` holds both sides' numbers.
pub fn session(key: &str, nonce: &str) -> ([u8; 32], [u8; 32]) {
    (
        mac(key, &format!("MisterHUB to page {nonce}")),
        mac(key, &format!("MisterHUB from page {nonce}")),
    )
}

/// The key a phone goes on with after using the invitation `key`, answering `nonce`.
pub fn own_key(key: &str, nonce: &str) -> String {
    let mut k = hmac(key, &format!("MisterHUB phone {nonce}"));
    k.truncate(32);
    k
}

/// HMAC-SHA256 of `text`, as hex.
pub fn hmac(key: &str, text: &str) -> String {
    mac(key, text).iter().map(|b| format!("{b:02x}")).collect()
}

fn mac(key: &str, text: &str) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > block.len() {
        block[..32].copy_from_slice(&Sha256::digest(key.as_bytes()));
    } else {
        block[..key.len()].copy_from_slice(key.as_bytes());
    }
    let pad = |with: u8| block.map(|b| b ^ with);
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(text.as_bytes())
        .finalize();
    Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize()
        .into()
}

/// A name for a phone as its page gives it: short, on one line, with nothing odd in it.
fn tidy(name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect::<String>()
        .trim()
        .to_owned();
    if name.is_empty() {
        "Phone".into()
    } else {
        name
    }
}

impl Book {
    fn invite(&mut self, key: String, now: u64) {
        self.invite = Some(Invite {
            key,
            until: now + GOOD_FOR,
            used: None,
        });
    }

    /// The phone whose key made `answer` out of `nonce`, letting in one that was invited.
    fn check(&mut self, nonce: &str, answer: &str, name: &str, now: u64) -> Option<Known> {
        if let Some(p) = (self.phones.iter_mut()).find(|p| same(&proof(&p.key, nonce), answer)) {
            p.seen = now;
            let known = Known {
                id: p.id.clone(),
                name: p.name.clone(),
                new: false,
                key: p.key.clone(),
            };
            self.settle(&known.id);
            return Some(known);
        }
        // `now` may be before the invitation was made, if the clock was put back.
        let invite = self
            .invite
            .as_ref()
            .filter(|i| now < i.until && i.until <= now + GOOD_FOR)?;
        if !same(&proof(&invite.key, nonce), answer) {
            return None;
        }
        // Trying again, it takes its own place.
        let before = invite.used.clone();
        let others = self
            .phones
            .iter()
            .filter(|p| Some(&p.id) != before.as_ref());
        if others.count() >= MOST {
            return None;
        }
        self.phones.retain(|p| Some(&p.id) != before.as_ref());
        let key = own_key(&invite.key, nonce);
        let used = invite.key.clone();
        let mut id = hmac(&key, "id");
        id.truncate(12);
        let p = Phone {
            id,
            key,
            name: tidy(name),
            added: now,
            seen: now,
        };
        self.phones.push(p.clone());
        if let Some(i) = &mut self.invite {
            i.used = Some(p.id.clone());
        }
        Some(Known {
            id: p.id,
            name: p.name,
            new: true,
            key: used,
        })
    }

    /// Phone `id` knows that it's in: the invitation it came with is used up.
    fn settle(&mut self, id: &str) {
        if (self.invite.as_ref()).is_some_and(|i| i.used.as_deref() == Some(id)) {
            self.invite = None;
        }
    }
}

/// Where the phones are kept.
pub enum Store {
    Secret,
    #[cfg(test)]
    Memory(std::sync::Mutex<Book>),
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Store {
    pub fn read(&self) -> Book {
        self.try_read().unwrap_or_default()
    }

    /// An error is that they can't be read just now, not that there are none.
    fn try_read(&self) -> anyhow::Result<Book> {
        match self {
            Store::Secret => Ok(secrets::read(secrets::PHONES)?
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default()),
            #[cfg(test)]
            Store::Memory(b) => Ok(b.lock().unwrap().clone()),
        }
    }

    /// Change the phones: Settings and the service both do, one at a time.
    fn change<T>(&self, how: impl FnOnce(&mut Book) -> T) -> anyhow::Result<T> {
        let _turn = match self {
            Store::Secret => crate::dirs::hold("phones.lock"),
            #[cfg(test)]
            Store::Memory(_) => None,
        };
        // Saved over, phones that couldn't be read would be forgotten.
        let mut book = self.try_read().context("reading the phones")?;
        let out = how(&mut book);
        match self {
            Store::Secret => {
                let text = serde_json::to_string(&book)?;
                secrets::set(secrets::PHONES, Some(&text)).context("saving the phones")?;
            }
            #[cfg(test)]
            Store::Memory(b) => *b.lock().unwrap() = book,
        }
        Ok(out)
    }

    /// A key for a new phone, in place of any that wasn't used.
    pub fn invite(&self) -> anyhow::Result<String> {
        let key = random_hex(16)?;
        self.change(|b| b.invite(key.clone(), now()))?;
        Ok(key)
    }

    /// Take back an invitation nobody has used.
    pub fn uninvite(&self) -> anyhow::Result<()> {
        self.change(|b| b.invite = None)
    }

    pub fn remove(&self, id: &str) -> anyhow::Result<()> {
        self.change(|b| b.phones.retain(|p| p.id != id))
    }

    /// Whether `id` hasn't been removed, as far as that can be told now.
    pub fn has(&self, id: &str) -> bool {
        (self.try_read()).map_or(true, |b| b.phones.iter().any(|p| p.id == id))
    }

    /// See [`Book::settle`].
    pub fn settle(&self, id: &str) -> anyhow::Result<()> {
        self.change(|b| b.settle(id))
    }

    pub fn check(&self, nonce: &str, answer: &str, name: &str) -> anyhow::Result<Option<Known>> {
        // Most wrong answers never get as far as writing anything.
        if self.read().check(nonce, answer, name, now()).is_none() {
            return Ok(None);
        }
        self.change(|b| b.check(nonce, answer, name, now()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A number to answer, as the server makes one for every page.
    fn number() -> String {
        random_hex(16).unwrap()
    }

    #[test]
    fn hmac_matches_the_standards_examples() {
        // RFC 4231, test case 2; then a key longer than a block is hashed first.
        assert_eq!(
            hmac("Jefe", "what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // The page works these out for itself: tests/settings/run.js has the same ones.
        let key = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            hmac(key, "MisterHUB page n1"),
            "069d218b5346b8837f7a9389d45b102caa23ce70c7a981ec0caa31edc416533c"
        );
        let own = hmac(key, "MisterHUB phone n1");
        assert_eq!(&own[..32], "3a0336391a7b1574531cb42759ba385b");
        let n = number();
        assert_eq!(proof(key, &n), hmac(key, &format!("MisterHUB page {n}")));
        let own = hmac(key, &format!("MisterHUB phone {n}"));
        assert_eq!(own_key(key, &n), own[..32]);
        assert_eq!(hmac(&"k".repeat(64), "x").len(), 64);
        assert_ne!(hmac(&"k".repeat(65), "x"), hmac(&"k".repeat(64), "x"));
    }

    #[test]
    fn an_invitation_works_once_and_not_for_long() {
        let mut b = Book::default();
        let [n1, n2, n3, n4] = std::array::from_fn(|_| number());
        b.invite("invitation".into(), 1000);
        assert_eq!(b.check(&n1, "wrong", "x", 1001), None);
        let late = proof("invitation", &n1);
        assert_eq!(b.check(&n1, &late, "x", 1000 + GOOD_FOR), None);
        // With the clock put back, it isn't good for longer either.
        assert_eq!(b.check(&n1, &late, "x", 10), None);

        let got = b
            .check(&n1, &proof("invitation", &n1), " My\nphone ", 1001)
            .unwrap();
        assert!(got.new);
        assert_eq!(got.name, "Myphone");
        // The connection dropped before it heard that: it tries again, and isn't there twice.
        let first = got.id;
        let got = b
            .check(&n2, &proof("invitation", &n2), "My phone", 1002)
            .unwrap();
        assert!(got.new && got.id != first);
        assert_eq!(b.phones.len(), 1);
        // Once it's heard from, the invitation is used up; the phone goes on with its own key.
        b.settle(&first);
        assert!(b.invite.is_some());
        b.settle(&got.id);
        assert_eq!(b.check(&n1, &proof("invitation", &n1), "other", 1002), None);
        let own = own_key("invitation", &n2);
        let again = b.check(&n3, &proof(&own, &n3), "ignored", 2000).unwrap();
        assert_eq!(
            again,
            Known {
                id: got.id,
                name: "My phone".into(),
                new: false,
                key: own.clone(),
            }
        );
        assert_eq!(b.phones[0].seen, 2000);
        // An answer to another number is no good.
        assert_eq!(b.check(&n4, &proof(&own, &n3), "x", 2001), None);
    }

    #[test]
    fn a_removed_phone_is_out() {
        let s = Store::Memory(Default::default());
        let [n, m] = std::array::from_fn(|_| number());
        let key = s.invite().unwrap();
        let known = s
            .check(&n, &proof(&key, &n), "Phone")
            .unwrap()
            .expect("the invited phone is let in");
        assert!(s.has(&known.id));
        s.remove(&known.id).unwrap();
        assert!(!s.has(&known.id));
        let own = own_key(&key, &n);
        assert_eq!(s.check(&m, &proof(&own, &m), "Phone").unwrap(), None);
        // Nor is one whose invitation was taken back.
        let key = s.invite().unwrap();
        s.uninvite().unwrap();
        assert_eq!(s.check(&n, &proof(&key, &n), "Phone").unwrap(), None);
    }

    #[test]
    fn names_are_kept_short_and_plain() {
        assert_eq!(tidy(""), "Phone");
        assert_eq!(tidy("\u{7}"), "Phone");
        assert_eq!(tidy(&"a".repeat(100)).len(), 40);
    }
}
