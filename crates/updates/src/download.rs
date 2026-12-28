//! Downloads a release's installer and opens it, each only as its manifest signed it.
//!
//! The signature covers the manifest, not the installer, so whoever can write to the CDN could put
//! another file at its address, and a browser would not notice. The program therefore downloads
//! the file itself, compares its size and SHA-256 with the manifest, and hashes it once more just
//! before it opens it. On Windows no other program can change the file between that and its start.

use crate::Offer;
use sha2::{Digest, Sha256};
use std::{
    fmt::Display,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

/// Why there is no installer to open, or why it did not open.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Trouble {
    Stopped,
    Differs,
    Gone,
    Unopened,
}

impl Trouble {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::Stopped => "The download stopped. Try again.",
            Self::Differs => "The download did not match the release, so it was deleted.",
            Self::Gone => "The download is no longer there. Download it again.",
            Self::Unopened => "Windows did not open the installer.",
        }
    }
}

fn stopped(error: impl Display) -> Trouble {
    tracing::warn!("the update did not download: {error}");
    Trouble::Stopped
}

/// Brings the installer into `folder` and says where it is. One already there, with the right
/// hash, is ready at once. `percent` hears how much has arrived.
pub(crate) async fn fetch(offer: &Offer, folder: &Path, percent: impl Fn(u8)) -> Result<PathBuf, Trouble> {
    let path = folder.join(&offer.name);
    let (there, wanted) = (path.clone(), offer.clone());
    if matches!(tokio::task::spawn_blocking(move || is_the_file(&hold(&there)?, &wanted)).await, Ok(Ok(true))) {
        return Ok(path);
    }
    let client = reqwest::Client::builder()
        .user_agent(crate::checker::USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(stopped)?;
    let mut response = client.get(&offer.url).send().await.map_err(stopped)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(stopped(response.status()));
    }
    let mut part = Part::create(&path, offer)?;
    while let Some(chunk) = response.chunk().await.map_err(stopped)? {
        part.take(&chunk)?;
        percent(part.percent());
    }
    part.keep()
}

/// An installer on its way: it is written beside its place as `<name>.part`, and takes that place
/// only once it is the file that was signed. Dropped before that, it is deleted.
///
/// It writes on the thread it is on, a few kilobytes at a time, so nothing is still being written
/// when the file is closed.
pub(crate) struct Part {
    file: Option<File>,
    part: PathBuf,
    path: PathBuf,
    hasher: Sha256,
    arrived: u64,
    size: u64,
    sha256: String,
}

impl Part {
    pub(crate) fn create(path: &Path, offer: &Offer) -> Result<Self, Trouble> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(stopped)?;
        }
        let part = path.with_file_name(format!("{}.part", offer.name));
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        // The App and the Bridge Service may both be asked for it, and only one of them writes it.
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
        let file = options.open(&part).map_err(stopped)?;
        Ok(Self {
            file: Some(file),
            part,
            path: path.to_path_buf(),
            hasher: Sha256::new(),
            arrived: 0,
            size: offer.size,
            sha256: offer.sha256.clone(),
        })
    }

    /// Writes what arrived next. More than was signed is not written.
    pub(crate) fn take(&mut self, chunk: &[u8]) -> Result<(), Trouble> {
        self.arrived += chunk.len() as u64;
        if self.arrived > self.size {
            return Err(Trouble::Differs);
        }
        self.hasher.update(chunk);
        match &mut self.file {
            Some(file) => file.write_all(chunk).map_err(stopped),
            None => Err(Trouble::Stopped),
        }
    }

    /// How much has arrived. The whole is only there once it was compared.
    pub(crate) fn percent(&self) -> u8 {
        (self.arrived * 100 / self.size.max(1)).min(99) as u8
    }

    /// Compares the whole file with what was signed, and puts it in its place.
    pub(crate) fn keep(mut self) -> Result<PathBuf, Trouble> {
        drop(self.file.take());
        let sha256 = hex::encode(std::mem::take(&mut self.hasher).finalize());
        if self.arrived != self.size || sha256 != self.sha256 {
            return Err(Trouble::Differs);
        }
        fs::rename(&self.part, &self.path).map_err(stopped)?;
        Ok(self.path.clone())
    }
}

impl Drop for Part {
    fn drop(&mut self) {
        // Closed first, since Windows deletes no file that is open like this one.
        drop(self.file.take());
        // Once it is in its place, there is nothing left here to delete.
        let _ = fs::remove_file(&self.part);
    }
}

/// Opens the installer to read it. On Windows nobody can write to it, replace it or delete it until
/// it is closed, and a link in its place is opened itself, not what it leads to.
fn hold(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};
        options.share_mode(FILE_SHARE_READ).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(path)
}

/// Whether the open file is the one that was signed. A link is not.
fn is_the_file(mut file: &File, offer: &Offer) -> io::Result<bool> {
    let about = file.metadata()?;
    if about.is_symlink() || about.len() != offer.size {
        return Ok(false);
    }
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher)?;
    Ok(hex::encode(hasher.finalize()) == offer.sha256)
}

/// Where the open file is, without a link on the way there. Its folders cannot be renamed while it
/// is open, so this leads to it for as long, while a link above it could be pointed elsewhere.
#[cfg(windows)]
fn place(file: &File, _path: &Path) -> io::Result<PathBuf> {
    use std::{
        ffi::OsString,
        os::windows::{ffi::OsStringExt, io::AsRawHandle},
    };
    use windows_sys::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, FILE_NAME_NORMALIZED, VOLUME_NAME_DOS};
    // No path in Windows is longer.
    let mut name = vec![0u16; 32_768];
    // SAFETY: `file` is open during the call, and Windows writes no more than the length it is given.
    let length = unsafe {
        GetFinalPathNameByHandleW(file.as_raw_handle(), name.as_mut_ptr(), name.len() as u32, FILE_NAME_NORMALIZED | VOLUME_NAME_DOS)
    };
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    name.truncate(length as usize);
    // Windows says `\\?\C:\x` and `\\?\UNC\server\x`, and starts programs from `C:\x` and `\\server\x`.
    let wide = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
    let (share, long) = (wide(r"\\?\UNC\"), wide(r"\\?\"));
    let name = match name.strip_prefix(&share[..]) {
        Some(rest) => [&wide(r"\\")[..], rest].concat(),
        None => name.strip_prefix(&long[..]).unwrap_or(&name).to_vec(),
    };
    Ok(OsString::from_wide(&name).into())
}

#[cfg(not(windows))]
fn place(_file: &File, path: &Path) -> io::Result<PathBuf> {
    Ok(path.to_path_buf())
}

/// Hands the installer to `open` if it is still the file that was signed, and deletes it if not.
pub(crate) fn open_checked(path: &Path, offer: &Offer, open: impl FnOnce(&Path) -> Result<(), Trouble>) -> Result<(), Trouble> {
    let checked = hold(path).and_then(|file| {
        Ok(if is_the_file(&file, offer)? { Some((place(&file, path)?, file)) } else { None })
    });
    match checked {
        // The file is held until `open` is back, and by then Windows has started the installer.
        Ok(Some((place, _held))) => open(&place),
        Ok(None) => {
            if let Err(error) = fs::remove_file(path) {
                tracing::warn!("the update that did not match could not be deleted: {error}");
            }
            Err(Trouble::Differs)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(Trouble::Gone),
        Err(error) => {
            tracing::warn!("the update could not be read again: {error}");
            Err(Trouble::Unopened)
        }
    }
}

/// Opens the installer, as a double-click does. Windows asks for permission, so this waits for the
/// answer and belongs on a thread of its own. A No there is an answer, not an error.
#[cfg(windows)]
pub(crate) fn open(path: &Path) -> Result<(), Trouble> {
    use std::{ffi::OsStr, mem::size_of, os::windows::ffi::OsStrExt};
    use windows_sys::Win32::{
        Foundation::ERROR_CANCELLED,
        UI::{
            Shell::{ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    };
    let wide = |text: &OsStr| text.encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let (verb, file) = (wide(OsStr::new("open")), wide(path.as_os_str()));
    let mut start = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // Without NOASYNC, Windows may be back before it has started the installer.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: both strings end in a zero and live until the call is over, and the rest may be null.
    if unsafe { ShellExecuteExW(&mut start) } != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
        return Ok(());
    }
    tracing::warn!("Windows did not open the update: {error}");
    Err(Trouble::Unopened)
}

/// No other system has an installer in the manifest yet (`platform`).
#[cfg(not(windows))]
pub(crate) fn open(_path: &Path) -> Result<(), Trouble> {
    Err(Trouble::Unopened)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample;

    /// The names of the files in a folder.
    fn files(folder: &Path) -> Vec<String> {
        fs::read_dir(folder).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect()
    }

    #[tokio::test]
    async fn a_checked_download_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        // Nothing listens at this address, should it be asked after all.
        let offer = Offer { url: "http://127.0.0.1:9/".into(), ..sample::offer() };
        let downloads = folder.path().join("Downloads");
        let path = downloads.join(&offer.name);

        let mut part = Part::create(&path, &offer).unwrap();
        part.take(b"Hello ").unwrap();
        assert_eq!(part.percent(), 54);
        assert_eq!(files(&downloads), [format!("{}.part", offer.name)], "it is not in its place before it was compared");
        part.take(b"world").unwrap();
        assert_eq!(part.percent(), 99);
        assert_eq!(part.keep(), Ok(path.clone()));
        assert_eq!(files(&downloads), [offer.name.clone()]);
        assert_eq!(fs::read(&path).unwrap(), sample::FILE);

        // There already, it is ready at once.
        assert_eq!(fetch(&offer, &downloads, |_| panic!("nothing to download")).await, Ok(path));
    }

    #[test]
    fn a_download_that_differs_is_deleted() {
        let folder = tempfile::tempdir().unwrap();
        let offer = sample::offer();
        let path = folder.path().join(&offer.name);
        let arrives = |chunks: &[&[u8]]| -> Result<PathBuf, Trouble> {
            let mut part = Part::create(&path, &offer)?;
            for chunk in chunks {
                part.take(chunk)?;
            }
            part.keep()
        };
        assert_eq!(arrives(&[b"Hello ", b"earth"]), Err(Trouble::Differs), "as long, with other bytes");
        assert!(files(folder.path()).is_empty());
        assert_eq!(arrives(&[b"Hello world", b"!"]), Err(Trouble::Differs), "longer than was signed");
        assert!(files(folder.path()).is_empty());
        assert_eq!(arrives(&[b"Hello"]), Err(Trouble::Differs), "shorter than was signed");
        assert!(files(folder.path()).is_empty());

        // The connection breaks: what had arrived goes too.
        let mut part = Part::create(&path, &offer).unwrap();
        part.take(b"Hello ").unwrap();
        drop(part);
        assert!(files(folder.path()).is_empty());

        // A file of that name that is another one is no reason to skip the download.
        fs::write(&path, b"Hello earth").unwrap();
        assert!(!is_the_file(&hold(&path).unwrap(), &offer).unwrap());
        assert_eq!(arrives(&[b"Hello world"]), Ok(path.clone()));
        assert_eq!(fs::read(&path).unwrap(), sample::FILE);
    }

    #[test]
    fn a_file_changed_later_is_not_opened() {
        let folder = tempfile::tempdir().unwrap();
        let offer = sample::offer();
        let path = folder.path().join(&offer.name);
        fs::write(&path, sample::FILE).unwrap();
        let mut opened = None;
        assert_eq!(open_checked(&path, &offer, |file| { opened = Some(file.to_path_buf()); Ok(()) }), Ok(()));
        // Windows may say the same path in another way, such as without a short name in it.
        assert_eq!(fs::canonicalize(opened.unwrap()).unwrap(), fs::canonicalize(&path).unwrap());

        // As long as before, so only its hash tells.
        fs::write(&path, b"Hello earth").unwrap();
        assert_eq!(open_checked(&path, &offer, |_| panic!("opened a file that was not signed")), Err(Trouble::Differs));
        assert!(!path.exists());
        assert_eq!(open_checked(&path, &offer, |_| panic!("opened nothing")), Err(Trouble::Gone));
    }

    #[cfg(windows)]
    #[test]
    fn nobody_changes_the_installer_while_it_opens() {
        let folder = tempfile::tempdir().unwrap();
        let offer = sample::offer();
        let (path, other) = (folder.path().join(&offer.name), folder.path().join("other.exe"));
        fs::write(&path, sample::FILE).unwrap();
        fs::write(&other, b"Hello earth").unwrap();
        let opening = open_checked(&path, &offer, |file| {
            assert!(fs::write(file, b"Hello earth").is_err(), "written to");
            assert!(fs::remove_file(file).is_err(), "deleted");
            assert!(fs::rename(&other, file).is_err(), "replaced");
            assert_eq!(fs::read(file).unwrap(), sample::FILE);
            Ok(())
        });
        assert_eq!(opening, Ok(()));
    }
}
