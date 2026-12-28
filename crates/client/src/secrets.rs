//! Client key and token storage.
//!
//! On Windows and iOS, secrets live in Credential Manager / Keychain under a
//! per-client service name (e.g. `"UniMatrix App"` or `"Playful"`), so sibling
//! clients pair independently without colliding. Elsewhere they live in the
//! client's own data folder, in files only its user can read.

use ed25519_dalek::SigningKey;
use std::path::Path;
use unimatrix_protocol::{generate_key, parse_secret_key};

pub const HUB_TOKEN: &str = "hub-token";
pub const SEALING_KEY: &str = "sealing-key";
pub const FORMER_KEYS: [&str; 2] = ["anthropic-api-key", "gemini-api-key"];

/// The rights of a file and of a folder that are for their user alone.
#[cfg(not(any(windows, target_os = "ios")))]
const OWN_FILE: u32 = 0o600;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) const OWN_FOLDER: u32 = 0o700;

/// Closes a file or folder of the client's to every other account on this computer. Where that can't be done, the
/// client says so and carries on with it as it is.
#[cfg(not(any(windows, target_os = "ios")))]
pub(crate) fn keep_private(path: &Path, rights: u32) {
    use std::os::unix::fs::PermissionsExt;
    let set = std::fs::set_permissions(path, std::fs::Permissions::from_mode(rights)).and_then(|()| std::fs::metadata(path));
    let reason = match set {
        Ok(found) if found.permissions().mode() & 0o077 == 0 => return,
        // Such as exFAT, which may report success and leave them as they were.
        Ok(_) => "its drive keeps no access rights".to_string(),
        Err(error) => error.to_string(),
    };
    eprintln!("other accounts on this computer may be able to read {}: {reason}", path.display());
}

/// Writes a file that is its user's alone from the moment it is made.
#[cfg(not(any(windows, target_os = "ios")))]
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(OWN_FILE).open(path).map_err(|e| e.to_string())?;
    // A file that was there before still has the rights it had.
    keep_private(path, OWN_FILE);
    file.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

/// What a file says, if it is there. One an earlier version wrote may be open to others, and is closed to them here.
#[cfg(not(any(windows, target_os = "ios")))]
fn read_private(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    keep_private(path, OWN_FILE);
    Some(text.trim().to_string())
}

/// Identifies where one client keeps its OS-keyring secrets.
#[derive(Clone, Debug)]
pub struct SecretStore {
    /// Service name in Windows Credential Manager / iOS Keychain.
    pub service: String,
    /// Optional environment variable whose value namespaces secrets per data folder.
    pub env_data_dir: Option<String>,
}

impl SecretStore {
    pub fn new(service: impl Into<String>, env_data_dir: Option<impl Into<String>>) -> Self {
        Self { service: service.into(), env_data_dir: env_data_dir.map(Into::into) }
    }

    fn secret_name(&self, secret: &str) -> String {
        use std::hash::{Hash, Hasher};
        let custom = self.env_data_dir.as_deref().and_then(std::env::var_os);
        match custom {
            None => secret.to_string(),
            Some(dir) => {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                dir.hash(&mut hasher);
                format!("{secret}-{:x}", hasher.finish())
            }
        }
    }

    #[cfg(any(windows, target_os = "ios"))]
    fn entry(&self, secret: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(&self.service, &self.secret_name(secret)).map_err(|e| e.to_string())
    }

    #[cfg(any(windows, target_os = "ios"))]
    pub fn load_or_create_signing_key(&self, _dir: &Path) -> Result<SigningKey, String> {
        let entry = keyring::Entry::new(&self.service, &self.secret_name("signing-key")).map_err(|e| e.to_string())?;
        // Preserve the exact legacy entry name for the default UniMatrix App install.
        let legacy = if self.service == "UniMatrix App" && self.env_data_dir.as_deref().and_then(std::env::var_os).is_none() {
            Some(keyring::Entry::new("UniMatrix App", "signing-key").map_err(|e| e.to_string())?)
        } else {
            None
        };
        let target = legacy.as_ref().unwrap_or(&entry);
        match target.get_password() {
            Ok(text) => parse_secret_key(&text).ok_or_else(|| "the signing key is damaged".to_string()),
            Err(keyring::Error::NoEntry) => {
                let key = generate_key();
                target.set_password(&hex::encode(key.to_bytes())).map_err(|e| e.to_string())?;
                Ok(key)
            }
            Err(error) => Err(error.to_string()),
        }
    }

    #[cfg(not(any(windows, target_os = "ios")))]
    pub fn load_or_create_signing_key(&self, dir: &Path) -> Result<SigningKey, String> {
        let path = dir.join("signing.key");
        if let Some(text) = read_private(&path) {
            return parse_secret_key(&text).ok_or_else(|| "the signing key is damaged".to_string());
        }
        let key = generate_key();
        write_private(&path, &hex::encode(key.to_bytes()))?;
        Ok(key)
    }

    #[cfg(any(windows, target_os = "ios"))]
    pub fn read(&self, _dir: &Path, secret: &str) -> Result<Option<String>, String> {
        match self.entry(secret)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    #[cfg(not(any(windows, target_os = "ios")))]
    pub fn read(&self, dir: &Path, secret: &str) -> Result<Option<String>, String> {
        Ok(read_private(&dir.join(self.secret_name(secret))))
    }

    #[cfg(any(windows, target_os = "ios"))]
    pub fn write(&self, _dir: &Path, secret: &str, value: &str) -> Result<(), String> {
        self.entry(secret)?.set_password(value).map_err(|e| e.to_string())
    }

    #[cfg(not(any(windows, target_os = "ios")))]
    pub fn write(&self, dir: &Path, secret: &str, value: &str) -> Result<(), String> {
        write_private(&dir.join(self.secret_name(secret)), value)
    }

    #[cfg(any(windows, target_os = "ios"))]
    pub fn delete(&self, _dir: &Path, secret: &str) -> Result<(), String> {
        match self.entry(secret)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }

    #[cfg(not(any(windows, target_os = "ios")))]
    pub fn delete(&self, dir: &Path, secret: &str) -> Result<(), String> {
        let _ = std::fs::remove_file(dir.join(self.secret_name(secret)));
        Ok(())
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn keys_are_their_users_alone_also_in_files_from_an_earlier_version() {
        let rights = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let store = SecretStore::new("UniMatrix Test", None::<&str>);

        let new = tempfile::tempdir().unwrap();
        store.load_or_create_signing_key(new.path()).unwrap();
        store.write(new.path(), HUB_TOKEN, "token").unwrap();
        assert_eq!(rights(&new.path().join("signing.key")), 0o600);
        assert_eq!(rights(&new.path().join(HUB_TOKEN)), 0o600);

        let former = tempfile::tempdir().unwrap();
        let key = generate_key();
        let files = [("signing.key", hex::encode(key.to_bytes())), (HUB_TOKEN, "token".to_string()), (SEALING_KEY, "sealing".to_string())];
        for (name, text) in &files {
            let path = former.path().join(name);
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        assert_eq!(store.load_or_create_signing_key(former.path()).unwrap().to_bytes(), key.to_bytes());
        assert_eq!(store.read(former.path(), HUB_TOKEN).unwrap().as_deref(), Some("token"));
        assert_eq!(store.read(former.path(), SEALING_KEY).unwrap().as_deref(), Some("sealing"));
        for (name, text) in &files {
            let path = former.path().join(name);
            assert_eq!(rights(&path), 0o600, "{name}");
            assert_eq!(&std::fs::read_to_string(&path).unwrap(), text, "{name}");
        }
    }
}
