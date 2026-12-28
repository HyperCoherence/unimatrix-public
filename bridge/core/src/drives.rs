//! The drives worktrees may go on when the owner chose another place for them than the data folder: the one a repository
//! is on, where that is another than the data folder's, and the one a folder they picked is on. Our folder there has the
//! data folder's rights. Windows alone has drives with letters, so elsewhere a repository is never on another.

use crate::engine::canonical_folder;
use std::path::{Component, Path, PathBuf, Prefix};

/// The root of the drive `repository` is on, such as `D:\`, when it and `data` are both on a drive with a letter and the
/// letters differ. Junctions are followed, and a mapped network drive counts as the share it stands for, which has none.
pub(crate) fn other_letter(data: &Path, repository: &str) -> Option<PathBuf> {
    let (own, other) = (letter_of(&data.to_string_lossy())?, letter_of(repository)?);
    (own != other).then(|| PathBuf::from(format!("{other}:\\")))
}

/// The same, only where that drive keeps rights: on one that doesn't, such as exFAT, setting them may report success and
/// do nothing.
pub(crate) fn other_drive(data: &Path, repository: &str) -> Option<PathBuf> {
    other_letter(data, repository).filter(|root| keeps_rights(root))
}

/// The letter of the drive `path` is on, in upper case.
fn letter_of(path: &str) -> Option<char> {
    let folder = canonical_folder(path);
    let Some(Component::Prefix(prefix)) = folder.components().next() else { return None };
    match prefix.kind() {
        Prefix::Disk(letter) => Some(char::from(letter).to_ascii_uppercase()),
        _ => None,
    }
}

/// Why the drive `folder` is on can't take worktrees, in plain words that follow the folder's name, if it can't.
pub(crate) fn unfit(folder: &str) -> Option<&'static str> {
    if on_share(folder) {
        return Some("is on a network share");
    }
    (!keeps_rights(&canonical_folder(folder))).then_some("is on a drive that keeps no access rights")
}

/// Whether `folder` is on a network share, a mapped network drive included.
#[cfg(windows)]
fn on_share(folder: &str) -> bool {
    letter_of(folder).is_none()
}

/// The same by the kind of file system it is on.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn on_share(folder: &str) -> bool {
    let Ok(path) = std::ffi::CString::new(folder) else { return false };
    // SAFETY: a statfs holds numbers alone, so zeros are one.
    let mut found: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: the path ends with a zero and lives through the call, and what is found is written into a local.
    if unsafe { libc::statfs(path.as_ptr(), &mut found) } != 0 {
        return false;
    }
    #[cfg(target_os = "macos")]
    let share = found.f_flags & (libc::MNT_LOCAL as u32) == 0;
    // NFS, SMB, CIFS and SMB 2, by the numbers in Linux's magic.h. The field's type differs between processors.
    #[cfg(target_os = "linux")]
    let share = matches!(found.f_type as u32, 0x6969 | 0x517B | 0xFF53_4D42 | 0xFE53_4D42);
    share
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn on_share(_folder: &str) -> bool {
    false
}

/// Whether the drive `folder` is on keeps rights.
#[cfg(windows)]
fn keeps_rights(folder: &Path) -> bool {
    rights::kept_on(folder)
}

/// Elsewhere [`same_rights`] finds out as it gives them.
#[cfg(not(windows))]
fn keeps_rights(_folder: &Path) -> bool {
    true
}

/// Gives the folder `to` exactly the rights `from` has, whatever the folder it is in would hand down.
#[cfg(windows)]
pub(crate) fn same_rights(from: &Path, to: &Path) -> std::io::Result<()> {
    rights::copy(from, to)
}

/// Elsewhere only the account the Bridge Service runs as gets into `to`, as into the data folder.
#[cfg(unix)]
pub(crate) fn same_rights(_from: &Path, to: &Path) -> std::io::Result<()> {
    if !keep_private(to)? {
        return Err(std::io::Error::other("its drive keeps no access rights"));
    }
    Ok(())
}

/// Makes `folder` if it isn't there yet, and closes it to every other account on this computer. Says whether that took:
/// a drive that keeps no rights, such as exFAT, may report success and leave them as they were.
#[cfg(unix)]
pub fn keep_private(folder: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(folder)?;
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    Ok(std::fs::metadata(folder)?.permissions().mode() & 0o077 == 0)
}

#[cfg(windows)]
mod rights {
    use std::{
        io::{Error, ErrorKind, Result},
        os::windows::ffi::OsStrExt,
        path::Path,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::{
            Authorization::{GetNamedSecurityInfoW, SetNamedSecurityInfoW, SE_FILE_OBJECT},
            ACL, DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
        },
        Storage::FileSystem::{GetVolumeInformationW, GetVolumePathNameW},
    };

    /// The flag of a volume that keeps rights, FILE_PERSISTENT_ACLS.
    const KEEPS_RIGHTS: u32 = 8;

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    /// Whether the drive `folder` is on keeps rights. One may be mounted in a folder of another, so its root is asked for.
    pub fn kept_on(folder: &Path) -> bool {
        let folder = wide(folder);
        // The drive's root is the start of the folder's path, with a backslash at its end.
        let mut root = vec![0u16; folder.len().max(260) + 1];
        // SAFETY: the path ends with a zero and lives through the call, and the root is written into a local of the length
        // given.
        if unsafe { GetVolumePathNameW(folder.as_ptr(), root.as_mut_ptr(), root.len() as u32) } == 0 {
            return false;
        }
        let mut flags = 0u32;
        // SAFETY: the path ends with a zero and lives through the call, the flags are written into a local, and nothing
        // else is asked for.
        let read = unsafe { GetVolumeInformationW(root.as_ptr(), null_mut(), 0, null_mut(), null_mut(), &mut flags, null_mut(), 0) };
        read != 0 && flags & KEEPS_RIGHTS != 0
    }

    pub fn copy(from: &Path, to: &Path) -> Result<()> {
        let (from, to) = (wide(from), wide(to));
        let mut rights: *mut ACL = null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: the path ends with a zero and lives through the call. Windows allocates the descriptor, which `rights`
        // points into.
        let read = unsafe { GetNamedSecurityInfoW(from.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), &mut rights, null_mut(), &mut descriptor) };
        if read != 0 {
            return Err(Error::from_raw_os_error(read as i32));
        }
        let done = if rights.is_null() {
            // No list of rights lets everyone in.
            Err(Error::new(ErrorKind::InvalidData, "the data folder has no list of rights"))
        } else {
            // Protected, so what the drive's root hands down is left out, and what the data folder inherited stays.
            let what = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
            // SAFETY: as above, and `rights` is not null and lives until the descriptor is freed.
            match unsafe { SetNamedSecurityInfoW(to.as_ptr(), SE_FILE_OBJECT, what, null_mut(), null_mut(), rights, null()) } {
                0 => Ok(()),
                code => Err(Error::from_raw_os_error(code as i32)),
            }
        };
        // SAFETY: Windows allocated the descriptor, and nothing points into it any more.
        unsafe { LocalFree(descriptor) };
        done
    }
}
