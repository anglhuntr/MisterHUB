//! Unpacking `.streamDeckPlugin` files, and Node.js for plugins written in JavaScript.

use std::io::{Cursor, Read};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};
use sha2::{Digest, Sha256};

use super::manifest::{self, Manifest};

/// Limits on what a plugin file may unpack to.
const MAX_BYTES: u64 = 512 << 20;
const MAX_FILES: usize = 20_000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A `.streamDeckPlugin` file read into memory: its folder name and its manifest.
pub struct Package {
    bytes: Vec<u8>,
    /// `<uuid>.sdPlugin`
    pub folder: String,
    pub manifest: Manifest,
}

impl Package {
    /// Read `path`: a zip holding one `<uuid>.sdPlugin` folder (some are zipped twice).
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        Self::from_bytes(bytes, 0)
    }

    /// `depth`: 0 for a plugin file as it comes.
    pub fn from_bytes(bytes: Vec<u8>, depth: u8) -> anyhow::Result<Self> {
        let mut zip = zip::ZipArchive::new(Cursor::new(&bytes))
            .context("this isn't a Stream Deck plugin file (not a zip)")?;
        let mut folder = None;
        for i in 0..zip.len() {
            let f = zip.by_index(i)?;
            let Some(name) = f.enclosed_name() else {
                continue;
            };
            let parts: Vec<String> = name
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            if parts.len() == 2
                && parts[1].eq_ignore_ascii_case("manifest.json")
                && parts[0].to_ascii_lowercase().ends_with(".sdplugin")
            {
                folder = Some(parts[0].clone());
                break;
            }
        }
        let Some(folder) = folder else {
            // Zipped twice: one file inside that is itself the plugin.
            if depth == 0 && zip.len() == 1 {
                let mut inner = Vec::new();
                zip.by_index(0)?.take(MAX_BYTES).read_to_end(&mut inner)?;
                return Self::from_bytes(inner, 1);
            }
            bail!("this file has no <name>.sdPlugin folder with a manifest.json");
        };
        let mut text = Vec::new();
        zip.by_name(&format!("{folder}/manifest.json"))?
            .take(4 << 20)
            .read_to_end(&mut text)?;
        let manifest = manifest::parse(&text)?;
        Ok(Self {
            bytes,
            folder,
            manifest,
        })
    }

    /// The file itself.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Unpack into `plugins_dir`, replacing an older copy. The plugin must not be running.
    pub fn install(&self, plugins_dir: &Path) -> anyhow::Result<PathBuf> {
        std::fs::create_dir_all(plugins_dir)?;
        let target = plugins_dir.join(&self.folder);
        let staging = plugins_dir.join(format!("{}.installing", self.folder));
        if staging.exists() {
            std::fs::remove_dir_all(&staging)?;
        }
        let result = self.unpack(&staging);
        if let Err(e) = result {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
        // The old copy steps aside whole, or stays: with one of its files in use, half of it
        // would be gone otherwise.
        let old = plugins_dir.join(format!("{}.old", self.folder));
        let _ = std::fs::remove_dir_all(&old);
        let replaces = target.exists();
        let moved = if replaces {
            std::fs::rename(&target, &old)
                .with_context(|| format!("replacing the old {}", target.display()))
        } else {
            Ok(())
        };
        let moved = moved.and_then(|()| {
            std::fs::rename(&staging, &target)
                .with_context(|| format!("moving it into {}", target.display()))
                .inspect_err(|_| {
                    if replaces {
                        let _ = std::fs::rename(&old, &target);
                    }
                })
        });
        if let Err(e) = moved {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
        let _ = std::fs::remove_dir_all(&old);
        Ok(target)
    }

    fn unpack(&self, staging: &Path) -> anyhow::Result<()> {
        let mut zip = zip::ZipArchive::new(Cursor::new(&self.bytes))?;
        if zip.len() > MAX_FILES {
            bail!("it has over {MAX_FILES} files");
        }
        let mut total = 0u64;
        let prefix = Path::new(&self.folder);
        for i in 0..zip.len() {
            let mut f = zip.by_index(i)?;
            let Some(name) = f.enclosed_name() else {
                bail!("it holds a file named {:?}, outside its folder", f.name());
            };
            let Ok(rel) = name.strip_prefix(prefix) else {
                continue;
            };
            if rel.as_os_str().is_empty() {
                continue;
            }
            let out = staging.join(rel);
            if f.is_dir() {
                std::fs::create_dir_all(&out)?;
                continue;
            }
            if total + f.size() > MAX_BYTES {
                bail!("it unpacks to over {} MB", MAX_BYTES >> 20);
            }
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut file = std::fs::File::create(&out)
                .with_context(|| format!("writing {}", out.display()))?;
            // The size a zip states isn't trusted: what's written counts.
            total += std::io::copy(&mut (&mut f).take(MAX_BYTES - total + 1), &mut file)?;
            if total > MAX_BYTES {
                bail!("it unpacks to over {} MB", MAX_BYTES >> 20);
            }
        }
        Ok(())
    }
}

/// Where MisterHUB keeps a Node.js of its own.
pub fn own_node() -> Option<PathBuf> {
    crate::dirs::local().map(|d| d.join("node").join(NODE))
}

/// Node.js's program.
#[cfg(windows)]
const NODE: &str = "node.exe";
#[cfg(unix)]
const NODE: &str = "node";

/// The oldest Node.js plugins are made for.
pub const NODE_MIN: u32 = 20;

/// A Node.js new enough for plugins: MisterHUB's own, or one on the PATH. With its version.
pub fn find_node() -> Option<(PathBuf, String)> {
    let on_path = std::env::var_os("PATH")
        .map(|p| {
            std::env::split_paths(&p)
                .map(|d| d.join(NODE))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    own_node()
        .into_iter()
        .chain(on_path)
        .filter(|p| p.is_file())
        .find_map(|p| {
            let v = node_version(&p)?;
            let major: u32 = v.trim_start_matches('v').split('.').next()?.parse().ok()?;
            (major >= NODE_MIN).then_some((p, v))
        })
}

fn node_version(node: &Path) -> Option<String> {
    let mut cmd = Command::new(node);
    cmd.arg("--version");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// On macOS and Linux, Node.js comes from the system's own installer (or nodejs.org).
#[cfg(unix)]
pub fn fetch_node() -> anyhow::Result<(PathBuf, String)> {
    bail!(
        "install Node.js {NODE_MIN} or newer (from nodejs.org or your package manager), then try again"
    )
}

/// The public keys of Node.js's releasers, as the Node.js README lists them under "Release
/// keys" and github.com/nodejs/release-keys publishes them. When Node.js adds a releaser,
/// add their key here.
#[cfg(windows)]
const NODE_KEYS: [&str; 8] = [
    include_str!("node-keys/5BE8A3F6C8A5C01D106C0AD820B1A390B168D356.asc"), // Antoine du Hamel
    include_str!("node-keys/DD792F5973C6DE52C432CBDAC77ABFA00DDBF2B7.asc"), // Juan José Arboleda
    include_str!("node-keys/F97B429D4DB00B9643F6A4C645D265CD0412B8B5.asc"), // Marco Ippolito
    include_str!("node-keys/890C08DB8579162FEE0DF9DB8BEAB4DFCF555EF4.asc"), // Rafael Gonzaga
    include_str!("node-keys/C82FA3AE1CBEDC6BE46B9360C43CEC45C17AB93C.asc"), // Richard Lau
    include_str!("node-keys/108F52B48DB57BB0CC439B2997B01419BD92F80A.asc"), // Ruy Adorno
    include_str!("node-keys/655F3B5C1FB3FA8D1A0CA6BDE4A7D232B936D2FD.asc"), // Stewart X Addison
    include_str!("node-keys/A363A499291CBBC940DD62E41F10027AF002F8B0.asc"), // Ulises Gascón
];

/// Check that `sig` (SHASUMS256.txt.sig) is a good signature over `sums` by one of Node.js's
/// releasers: their main key, or a signing subkey their main key vouches for.
#[cfg(windows)]
fn node_signed(sums: &[u8], sig: &[u8]) -> anyhow::Result<()> {
    use pgp::composed::{Deserializable, DetachedSignature, SignedPublicKey};
    use pgp::packet::SignatureType;

    let sig = DetachedSignature::from_bytes(sig)
        .map_err(|e| anyhow::anyhow!("nodejs.org's signature can't be read: {e}"))?;
    for armored in NODE_KEYS {
        let Ok((key, _)) = SignedPublicKey::from_string(armored) else {
            continue;
        };
        if key.verify_bindings().is_err() {
            continue;
        }
        if sig.verify(&key, sums).is_ok() {
            return Ok(());
        }
        for sub in &key.public_subkeys {
            let signing = sub
                .signatures
                .iter()
                .all(|s| s.typ() == Some(SignatureType::SubkeyBinding))
                && sub.signatures.iter().any(|s| s.key_flags().sign());
            if signing && sig.verify(sub, sums).is_ok() {
                return Ok(());
            }
        }
    }
    bail!(
        "nodejs.org's checksums aren't signed by a Node.js releaser MisterHUB knows, so nothing \
         was downloaded. If Node.js has a new releaser, a newer MisterHUB will know them."
    )
}

/// Download the official Node.js 24 for Windows from nodejs.org, check that its checksum list
/// is signed by a Node.js releaser and that the download matches it, and keep just `node.exe`
/// in [`own_node`]'s place.
#[cfg(windows)]
pub fn fetch_node() -> anyhow::Result<(PathBuf, String)> {
    let dest = own_node().context("%LOCALAPPDATA% is not set")?;
    let arch = match std::env::var("PROCESSOR_ARCHITECTURE") {
        Ok(a) if a.eq_ignore_ascii_case("ARM64") => "arm64",
        _ => "x64",
    };
    let base = "https://nodejs.org/dist/latest-v24.x/";
    let tmp = std::env::temp_dir().join(format!("misterhub-node-{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    let result = (|| {
        let sums_file = tmp.join("SHASUMS256.txt");
        let sig_file = tmp.join("SHASUMS256.txt.sig");
        download(&format!("{base}SHASUMS256.txt"), &sums_file)?;
        download(&format!("{base}SHASUMS256.txt.sig"), &sig_file)?;
        // Read once: the bytes checked are the bytes used.
        let sums = std::fs::read(&sums_file)?;
        node_signed(&sums, &std::fs::read(&sig_file)?)?;
        let sums = String::from_utf8(sums).context("nodejs.org's checksum list isn't text")?;
        let suffix = format!("-win-{arch}.zip");
        let (hash, name) = sums
            .lines()
            .filter_map(|l| l.split_once("  "))
            // An older list is signed just as well: it must be for the version asked for.
            .find(|(_, n)| n.starts_with("node-v24.") && n.ends_with(&suffix))
            .context("nodejs.org lists no Windows build of Node.js 24")?;
        let zip_file = tmp.join(name);
        download(&format!("{base}{name}"), &zip_file)?;
        let bytes = std::fs::read(&zip_file)?;
        let got: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if !got.eq_ignore_ascii_case(hash.trim()) {
            bail!("the download doesn't match nodejs.org's checksum; nothing was kept");
        }
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes))?;
        let inner = format!("{}/node.exe", name.trim_end_matches(".zip"));
        let mut exe = Vec::new();
        zip.by_name(&inner)
            .context("the download has no node.exe")?
            .read_to_end(&mut exe)?;
        let dir = dest.parent().context("no folder for node.exe")?;
        std::fs::create_dir_all(dir)?;
        let part = dest.with_extension("exe.part");
        std::fs::write(&part, exe)?;
        std::fs::rename(&part, &dest)?;
        let version = node_version(&dest).context("the downloaded node.exe doesn't start")?;
        Ok((dest.clone(), version))
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

/// Fetch `url` (https only) into `out` with Windows' own curl.
#[cfg(windows)]
fn download(url: &str, out: &Path) -> anyhow::Result<()> {
    let curl = std::env::var_os("SystemRoot")
        .map(|r| PathBuf::from(r).join("System32").join("curl.exe"))
        .filter(|p| p.is_file())
        .context("Windows' curl.exe is missing")?;
    let status = Command::new(curl)
        .args(["-fsSL", "--proto", "=https", "--retry", "2", "-o"])
        .arg(out)
        .arg(url)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .context("starting curl")?;
    if !status.success() {
        bail!("downloading {url} failed ({status})");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        let mut w = zip::ZipWriter::new(&mut buf);
        for (name, data) in files {
            w.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
        buf.into_inner()
    }

    #[test]
    fn installs_and_refuses_escapes() {
        let manifest = br#"{"Name":"T","CodePath":"t.exe","Actions":[]}"#;
        let good = zip_of(&[
            ("com.t.sdPlugin/manifest.json", manifest),
            ("com.t.sdPlugin/imgs/a.png", b"png"),
        ]);
        // Zipped twice.
        let twice = zip_of(&[("com.t.streamDeckPlugin", &good)]);
        let p = Package::from_bytes(twice, 0).unwrap();
        assert_eq!(p.folder, "com.t.sdPlugin");
        let dir = std::env::temp_dir().join(format!("mh-install-test-{}", std::process::id()));
        let target = p.install(&dir).unwrap();
        assert!(target.join("imgs").join("a.png").is_file());
        // Installing again replaces it.
        Package::from_bytes(good, 0).unwrap().install(&dir).unwrap();
        let bad = zip_of(&[
            ("com.t.sdPlugin/manifest.json", manifest),
            ("../evil.txt", b"x"),
        ]);
        assert!(Package::from_bytes(bad, 0).unwrap().install(&dir).is_err());
        assert!(!dir.with_file_name("evil.txt").exists());
        assert!(Package::from_bytes(zip_of(&[("x.txt", b"x")]), 0).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(windows)]
    fn every_node_key_reads_and_is_self_consistent() {
        use pgp::composed::{Deserializable, SignedPublicKey};
        use pgp::types::KeyDetails;
        // The fingerprints the Node.js README lists, in NODE_KEYS' order.
        let listed = [
            "5BE8A3F6C8A5C01D106C0AD820B1A390B168D356",
            "DD792F5973C6DE52C432CBDAC77ABFA00DDBF2B7",
            "F97B429D4DB00B9643F6A4C645D265CD0412B8B5",
            "890C08DB8579162FEE0DF9DB8BEAB4DFCF555EF4",
            "C82FA3AE1CBEDC6BE46B9360C43CEC45C17AB93C",
            "108F52B48DB57BB0CC439B2997B01419BD92F80A",
            "655F3B5C1FB3FA8D1A0CA6BDE4A7D232B936D2FD",
            "A363A499291CBBC940DD62E41F10027AF002F8B0",
        ];
        for (armored, want) in NODE_KEYS.iter().zip(listed) {
            let (key, _) = SignedPublicKey::from_string(armored).unwrap();
            key.verify_bindings().unwrap();
            assert_eq!(format!("{:X}", key.fingerprint()), want);
        }
    }

    #[test]
    #[cfg(windows)]
    fn node_checksums_need_a_releasers_signature() {
        // nodejs.org/dist/latest-v24.x/ on 2026-12-17 (v24.24.0).
        let sums = include_bytes!("testdata/SHASUMS256.txt");
        let sig = include_bytes!("testdata/SHASUMS256.txt.sig");
        node_signed(sums, sig).unwrap();
        // One changed checksum.
        let mut forged = sums.to_vec();
        let at = forged.iter().position(|b| b.is_ascii_hexdigit()).unwrap();
        forged[at] = if forged[at] == b'0' { b'1' } else { b'0' };
        assert!(node_signed(&forged, sig).is_err());
        // Line endings changed: still not the signed bytes.
        let crlf = String::from_utf8_lossy(sums).replace('\n', "\r\n");
        assert!(node_signed(crlf.as_bytes(), sig).is_err());
        // No signature, or not a signature.
        assert!(node_signed(sums, b"").is_err());
        assert!(node_signed(sums, sums).is_err());
    }
}
