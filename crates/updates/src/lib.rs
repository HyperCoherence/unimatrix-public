//! Whether a newer UniMatrix is out, for the App and the Bridge Service on a computer.
//!
//! Both read one public file, the manifest of the latest release, at the start and every four
//! hours (`checker`). It is signed, and only the key in `release-key.pub` signs it. A newer
//! version is offered, never installed: a press downloads its installer and checks it against
//! the manifest (`download`), and another one opens it.
//!
//! While `release-key.pub` is empty there is no key yet, and nothing is read at all.
//!
//! The file is an envelope of two strings: `signed`, the manifest as JSON text, and `signature`,
//! Ed25519 over the UTF-8 bytes of that text. The manifest holds `format` (1), `version`,
//! `commit`, `date`, `note` and `files`, which has a `url`, a `size` and a `sha256` for each
//! platform, all of them in the release's own folder on the CDN.

use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;
use serde_json::{Map, Value};

mod checker;
mod download;

pub use checker::{folder, Phase, Reply, Shown, Updates, View};

/// The key the releases are signed with, as 64 hex digits, or nothing while there is none.
pub const KEY: &str = include_str!("../release-key.pub").trim_ascii();

/// The manifest of the latest release.
const MANIFEST: &str = "https://unimatrix-cdn.hypercoherence.com/releases/latest.json";
/// Where every release has a folder of its own, called `<version>-<commit>`.
const RELEASES: &str = "https://unimatrix-cdn.hypercoherence.com/releases/";
/// The only form of manifest this program knows.
const FORMAT: u64 = 1;
const LONGEST_NOTE: usize = 200;

/// What a manifest calls the installer for this computer, if it has one. Another system joins by
/// adding its key here.
pub fn platform() -> Option<&'static str> {
    cfg!(all(windows, target_arch = "x86_64")).then_some("windows-x64")
}

/// Whether this program looks for updates at all: not in a development build, not where there is
/// no installer to offer, and not while there is no key to check a manifest with.
pub fn runs_here(key: &str) -> bool {
    runs(cfg!(debug_assertions), platform(), key)
}

fn runs(development: bool, platform: Option<&str>, key: &str) -> bool {
    !development && platform.is_some() && !key.is_empty()
}

/// A newer version, and the installer for this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub version: String,
    /// The day it was released, as `2026-12-22`.
    pub date: String,
    /// What is new, in a line.
    pub note: String,
    pub(crate) url: String,
    /// The installer's file name.
    pub(crate) name: String,
    pub(crate) size: u64,
    pub(crate) sha256: String,
}

impl Offer {
    /// Whether both offer the same installer.
    pub(crate) fn same_file(&self, other: &Offer) -> bool {
        self.url == other.url && self.size == other.size && self.sha256 == other.sha256
    }
}

/// What an answer from the CDN comes to.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Newer(Offer),
    /// A sound manifest without anything for this program: not newer, or not for this computer.
    Nothing,
    /// Not a manifest this program can trust or read.
    Broken,
}

#[derive(Deserialize)]
struct Envelope {
    signed: String,
    signature: String,
}

#[derive(Deserialize)]
struct Manifest {
    format: u64,
    version: String,
    commit: String,
    date: String,
    note: String,
    /// By platform. Only this computer's is read, so another one may take any form.
    files: Map<String, Value>,
}

#[derive(Deserialize)]
struct File {
    url: String,
    size: u64,
    sha256: String,
}

/// Whether version `theirs` is newer than `ours`, number by number, so 0.7.9 is older than
/// 0.7.138. Anything that isn't three whole numbers is not newer.
pub fn newer(theirs: &str, ours: &str) -> bool {
    matches!((numbers(theirs), numbers(ours)), (Some(theirs), Some(ours)) if theirs > ours)
}

fn numbers(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.split('.').map(|part| {
        let digits = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        if digits { part.parse::<u64>().ok() } else { None }
    });
    let found = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(found)
}

/// What the file the CDN serves offers the program running as version `running` on `platform`,
/// once its signature is `key`'s.
pub fn offer(bytes: &[u8], key: &str, running: &str, platform: &str) -> Answer {
    match read(bytes, key, platform) {
        None => Answer::Broken,
        Some((version, Some(offer))) if newer(&version, running) => Answer::Newer(offer),
        Some(_) => Answer::Nothing,
    }
}

/// The version in a sound manifest and what it has for `platform`, or None when it isn't sound.
/// The signature is checked before anything inside is looked at.
fn read(bytes: &[u8], key: &str, platform: &str) -> Option<(String, Option<Offer>)> {
    let envelope: Envelope = serde_json::from_slice(bytes).ok()?;
    let key: [u8; 32] = hex::decode(key).ok()?.try_into().ok()?;
    let signature: [u8; 64] = hex::decode(&envelope.signature).ok()?.try_into().ok()?;
    VerifyingKey::from_bytes(&key).ok()?.verify_strict(envelope.signed.as_bytes(), &Signature::from_bytes(&signature)).ok()?;

    let manifest: Manifest = serde_json::from_str(&envelope.signed).ok()?;
    let Manifest { format, version, commit, date, note, files } = manifest;
    let sound = format == FORMAT
        && numbers(&version).is_some()
        && is_hex(&commit, 7, 40)
        && is_day(&date)
        && is_line(&note)
        && !files.is_empty();
    if !sound {
        return None;
    }
    let Some(file) = files.get(platform) else { return Some((version, None)) };
    let File { url, size, sha256 } = serde_json::from_value(file.clone()).ok()?;
    let name = url.strip_prefix(&format!("{RELEASES}{version}-{commit}/"))?.to_string();
    if !is_file_name(&name) || size == 0 || !is_hex(&sha256, 64, 64) {
        return None;
    }
    let offer = Offer { version: version.clone(), date, note, url, name, size, sha256 };
    Some((version, Some(offer)))
}

/// Between `least` and `most` lower-case hex digits.
fn is_hex(text: &str, least: usize, most: usize) -> bool {
    (least..=most).contains(&text.len()) && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// A day such as `2026-12-22`.
fn is_day(text: &str) -> bool {
    text.len() == 10 && text.bytes().enumerate().all(|(at, byte)| if at == 4 || at == 7 { byte == b'-' } else { byte.is_ascii_digit() })
}

/// One line of plain text, not longer than a note may be.
fn is_line(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= LONGEST_NOTE && !text.chars().any(char::is_control)
}

/// A file name that names nothing but a file in the folder it is put in.
fn is_file_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// A made-up release, signed with a key only tests use. The script that publishes a release tests
/// with the same one, so both read the format alike.
#[cfg(test)]
pub(crate) mod sample {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    pub(crate) const KEY: &str = "79b5562e8fe654f94078b112e8a98ba7901f853ae695bed7e0e3910bad049664";
    pub(crate) const PLATFORM: &str = "windows-x64";
    /// What the file of the sample release holds.
    pub(crate) const FILE: &[u8] = b"Hello world";
    pub(crate) const ENVELOPE: &str = r#"{"signed":"{\"format\":1,\"version\":\"0.7.150\",\"commit\":\"1a2b3c4\",\"date\":\"2026-12-22\",\"note\":\"Sample note.\",\"files\":{\"windows-x64\":{\"url\":\"https://unimatrix-cdn.hypercoherence.com/releases/0.7.150-1a2b3c4/UniMatrix-Setup-0.7.150-x64.exe\",\"size\":11,\"sha256\":\"64ec88ca00b268e5ba1a35678a1b5316d212f4f366b2477232534a8aeca37f3c\"}}}","signature":"35414761b76b8bdb9931e1b47e9207b2923a83320e0d21ce5094e44bf8d3c313f64e8e9c5698fc5812e7b1af4e2895fdd3d285bba28e226ed9effc556ecd9406"}"#;

    /// What the sample offers a program that is older.
    pub(crate) fn offer() -> Offer {
        Offer {
            version: "0.7.150".into(),
            date: "2026-12-22".into(),
            note: "Sample note.".into(),
            url: "https://unimatrix-cdn.hypercoherence.com/releases/0.7.150-1a2b3c4/UniMatrix-Setup-0.7.150-x64.exe".into(),
            name: "UniMatrix-Setup-0.7.150-x64.exe".into(),
            size: 11,
            sha256: "64ec88ca00b268e5ba1a35678a1b5316d212f4f366b2477232534a8aeca37f3c".into(),
        }
    }

    /// The sample's manifest, to change something in.
    pub(crate) fn manifest() -> Value {
        let envelope: Value = serde_json::from_str(ENVELOPE).unwrap();
        serde_json::from_str(envelope["signed"].as_str().unwrap()).unwrap()
    }

    /// A manifest signed with the tests' key.
    pub(crate) fn signed(manifest: &str) -> Vec<u8> {
        signed_with([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32], manifest)
    }

    pub(crate) fn signed_with(key: [u8; 32], manifest: &str) -> Vec<u8> {
        let signature = SigningKey::from_bytes(&key).sign(manifest.as_bytes());
        serde_json::json!({ "signed": manifest, "signature": hex::encode(signature.to_bytes()) }).to_string().into_bytes()
    }

    /// The sample released as another version.
    pub(crate) fn released_as(version: &str) -> Vec<u8> {
        let mut manifest = manifest();
        manifest["version"] = version.into();
        manifest["files"][PLATFORM]["url"] = format!("{RELEASES}{version}-1a2b3c4/UniMatrix-Setup-{version}-x64.exe").into();
        signed(&manifest.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sample::{manifest, signed, signed_with, ENVELOPE, PLATFORM};

    const OLDER: &str = "0.7.149";

    /// What the sample's manifest comes to once `change` was made and it was signed again.
    fn changed(change: impl FnOnce(&mut Value)) -> Answer {
        let mut manifest = manifest();
        change(&mut manifest);
        offer(&signed(&manifest.to_string()), sample::KEY, OLDER, PLATFORM)
    }

    #[test]
    fn the_sample_manifest_is_offered() {
        assert_eq!(offer(ENVELOPE.as_bytes(), sample::KEY, OLDER, PLATFORM), Answer::Newer(sample::offer()));
        // Signed again here, it is the same to a program.
        assert_eq!(changed(|_| {}), Answer::Newer(sample::offer()));
        // What a later release adds is passed over: fields, and platforms in a form of their own.
        let later = changed(|manifest| {
            manifest["minimum"] = "0.7.0".into();
            manifest["files"]["windows-x64"]["mirror"] = "https://example.com".into();
            manifest["files"]["macos-arm64-bridge-dmg"] = serde_json::json!(["another", "form"]);
        });
        assert_eq!(later, Answer::Newer(sample::offer()));
    }

    #[test]
    fn a_changed_or_foreign_signature_is_broken() {
        let broken = |envelope: &[u8], key: &str| assert_eq!(offer(envelope, key, OLDER, PLATFORM), Answer::Broken);
        broken(ENVELOPE.replace("Sample note.", "Another note").as_bytes(), sample::KEY);
        broken(ENVELOPE.replace("35414761", "35414762").as_bytes(), sample::KEY);
        broken(ENVELOPE.replace("cd9406\"", "cd94\"").as_bytes(), sample::KEY);
        // Signed by somebody else.
        let foreign = signed_with([7; 32], &manifest().to_string());
        broken(&foreign, sample::KEY);
        // And read with another key, a damaged one or none.
        broken(ENVELOPE.as_bytes(), &"ab".repeat(32));
        broken(ENVELOPE.as_bytes(), &sample::KEY[..62]);
        broken(ENVELOPE.as_bytes(), "");
    }

    #[test]
    fn versions_compare_by_number() {
        for (theirs, ours) in [("0.7.138", "0.7.9"), ("0.7.150", "0.7.149"), ("0.10.0", "0.9.99"), ("1.0.0", "0.99.999")] {
            assert!(newer(theirs, ours), "{theirs} is newer than {ours}");
            assert!(!newer(ours, theirs), "{ours} is older than {theirs}");
        }
        assert!(!newer("0.7.150", "0.7.150"));
        for odd in ["", "1", "0.8", "0.8.1.0", "0.8.", ".8.1", "0.8.x", "0.8.+1", "0.8.-1", " 0.8.1", "0.8.1-beta", "0.8.1 (1a2b3c4)", "0.8.99999999999999999999"] {
            assert!(!newer(odd, "0.7.150"), "{odd:?} is no version");
            assert!(!newer("0.8.0", odd), "nothing is newer than {odd:?}");
        }
    }

    #[test]
    fn an_older_or_equal_version_offers_nothing() {
        for running in ["0.7.150", "0.7.151", "0.8.0", "1.0.0"] {
            assert_eq!(offer(ENVELOPE.as_bytes(), sample::KEY, running, PLATFORM), Answer::Nothing, "running {running}");
        }
        // Newer, but with no file for this computer.
        assert_eq!(offer(ENVELOPE.as_bytes(), sample::KEY, OLDER, "linux-x64-app-deb"), Answer::Nothing);
    }

    #[test]
    fn a_broken_manifest_offers_nothing() {
        for answer in ["", "null", "[]", "{}", "<html>Not found</html>", r#"{"signed":"{}"}"#, r#"{"signed":{},"signature":""}"#] {
            assert_eq!(offer(answer.as_bytes(), sample::KEY, OLDER, PLATFORM), Answer::Broken, "{answer}");
        }
        // Signed well, with something in it that is not as it should be.
        assert_eq!(offer(&signed("not JSON"), sample::KEY, OLDER, PLATFORM), Answer::Broken);
        let odd: [(&str, Value); 16] = [
            ("/format", 2.into()),
            ("/format", "1".into()),
            ("/version", "0.7".into()),
            ("/version", "0.7.150-beta".into()),
            ("/commit", "1a2b3c".into()),
            ("/commit", "../../x".into()),
            ("/date", "22.12.2026".into()),
            ("/note", "".into()),
            ("/note", "Two\nlines".into()),
            ("/note", "n".repeat(201).into()),
            ("/files", serde_json::json!({})),
            ("/files/windows-x64", Value::Null),
            ("/files/windows-x64/size", 0.into()),
            ("/files/windows-x64/size", "11".into()),
            ("/files/windows-x64/sha256", "64ec88ca".into()),
            ("/files/windows-x64/sha256", "Z".repeat(64).into()),
        ];
        for (place, value) in odd {
            let told = format!("{place} as {value}");
            assert_eq!(changed(|manifest| *manifest.pointer_mut(place).unwrap() = value), Answer::Broken, "{told}");
        }
        // A note is counted in characters, not in bytes.
        assert!(matches!(changed(|manifest| manifest["note"] = "ü".repeat(200).into()), Answer::Newer(_)));
    }

    #[test]
    fn a_download_outside_the_release_is_broken() {
        let release = "https://unimatrix-cdn.hypercoherence.com/releases/0.7.150-1a2b3c4";
        let elsewhere = [
            "https://example.com/releases/0.7.150-1a2b3c4/UniMatrix-Setup-0.7.150-x64.exe".to_string(),
            "http://unimatrix-cdn.hypercoherence.com/releases/0.7.150-1a2b3c4/UniMatrix-Setup-0.7.150-x64.exe".to_string(),
            "https://unimatrix-cdn.hypercoherence.com.example.com/releases/0.7.150-1a2b3c4/Setup.exe".to_string(),
            "https://unimatrix-cdn.hypercoherence.com@example.com/releases/0.7.150-1a2b3c4/Setup.exe".to_string(),
            "https://unimatrix-cdn.hypercoherence.com/releases/0.7.149-1a2b3c4/Setup.exe".to_string(),
            "https://unimatrix-cdn.hypercoherence.com/Setup.exe".to_string(),
            release.to_string(),
            format!("{release}/"),
            format!("{release}/."),
            format!("{release}/.."),
            format!("{release}/../0.7.149-1a2b3c4/Setup.exe"),
            format!("{release}/sub/Setup.exe"),
            format!("{release}/..\\Setup.exe"),
            format!("{release}/C:Setup.exe"),
            format!("{release}/Setup%2F.exe"),
            format!("{release}/Setup.exe?x=1"),
            format!("{release}/Set up.exe"),
        ];
        for url in elsewhere {
            assert_eq!(changed(|manifest| manifest["files"]["windows-x64"]["url"] = url.clone().into()), Answer::Broken, "{url}");
        }
    }

    #[test]
    fn without_a_key_nothing_runs() {
        assert!(runs(false, Some(PLATFORM), sample::KEY));
        assert!(!runs(false, Some(PLATFORM), ""), "no key");
        assert!(!runs(true, Some(PLATFORM), sample::KEY), "a development build");
        assert!(!runs(false, None, sample::KEY), "nothing to offer on this system");
        assert!(!runs_here(""));
    }
}
