//! What a page and MisterHUB say to each other, sealed: nobody else on the network can read it,
//! change it, or say it again later.
//!
//! Each connection has keys of its own, one for each way, worked out from the key the page
//! proved it has and a random number from each side. Every message is sealed with
//! ChaCha20-Poly1305 (RFC 8439), counting from 0, so one that's missing, repeated or out of
//! turn doesn't open. `ui/seal.js` is the page's side of it.
//!
//! What it doesn't hide: that a page is open, when something is sent and about how much. And
//! someone who writes it all down and gets hold of the phone's key later can read it then.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};

/// One way of a connection.
pub struct Seal {
    cipher: ChaCha20Poly1305,
    count: u64,
}

impl Seal {
    pub fn new(key: &[u8; 32]) -> Self {
        Self {
            cipher: ChaCha20Poly1305::new(key.into()),
            count: 0,
        }
    }

    /// The next message's number, which is never used again with this key.
    fn next(&mut self) -> Nonce {
        // Twelve bytes: four of nothing, then the count.
        let n = (u128::from(self.count) << 32).to_le_bytes();
        self.count += 1;
        std::array::from_fn::<u8, 12, _>(|i| n[i]).into()
    }

    /// `plain`, sealed as the next message.
    pub fn seal(&mut self, plain: &[u8]) -> Option<Vec<u8>> {
        let n = self.next();
        self.cipher.encrypt(&n, plain).ok()
    }

    /// What's in `sealed`, if it's the next message and nobody touched it.
    pub fn open(&mut self, sealed: &[u8]) -> Option<Vec<u8>> {
        let n = self.next();
        self.cipher.decrypt(&n, sealed).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::on_screen::phones;
    use serde_json::Value as Json;

    /// The examples `tests/settings/run.js` checks the page and Node's own cipher against.
    fn example() -> Json {
        let at = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/settings/seal.json"
        );
        serde_json::from_str(&std::fs::read_to_string(at).unwrap()).unwrap()
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn seals_as_the_page_does() {
        let e = example();
        let of = |f: &str| e[f].as_str().unwrap();
        let both = format!("{} {}", of("nonce"), of("mine"));
        assert_eq!(phones::proof(of("key"), &both), of("proof"));
        assert_eq!(phones::own_key(of("key"), &both), of("own"));
        let (to, from) = phones::session(of("key"), &both);
        for (key, way) in [(to, "to"), (from, "from")] {
            let mut s = Seal::new(&key);
            for m in e[way].as_array().unwrap() {
                let sealed = s.seal(m[0].as_str().unwrap().as_bytes()).unwrap();
                assert_eq!(hex(&sealed), m[1].as_str().unwrap());
            }
        }
    }

    #[test]
    fn opens_only_the_next_message_untouched() {
        let number = || crate::api::random_hex(16).unwrap();
        let (mut key, _) = phones::session(&number(), &number());
        let mut from = Seal::new(&key);
        let sealed: Vec<_> = (0..3).map(|i| from.seal(&[i; 40]).unwrap()).collect();
        assert_ne!(sealed[0][..40], [0; 40]);

        let mut to = Seal::new(&key);
        assert_eq!(to.open(&sealed[0]).unwrap(), [0; 40]);
        assert_eq!(to.open(&sealed[1]).unwrap(), [1; 40]);
        // Said again, or with one left out.
        assert_eq!(to.open(&sealed[1]), None);
        assert_eq!(Seal::new(&key).open(&sealed[1]), None);
        // Any byte changed, and any cut short.
        for i in 0..sealed[0].len() {
            let mut bad = sealed[0].clone();
            bad[i] ^= 1;
            assert_eq!(Seal::new(&key).open(&bad), None);
            assert_eq!(Seal::new(&key).open(&sealed[0][..i]), None);
        }
        key[0] ^= 1;
        assert_eq!(Seal::new(&key).open(&sealed[0]), None);
    }
}
