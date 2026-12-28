//! The Bridge Service's own folder for what it gives the programs it starts, such as the file that tells Claude Code
//! where a conversation's tools are.
//!
//! It lies in the data folder, where only the account the Bridge Service runs as gets in. The computer's temp folder is
//! no place for these: on Linux, and for a service that runs as root on a Mac, every account can write there, and so put
//! a file, a link or an agent program's settings first, wherever the Bridge Service will look.

use std::{
    io::Result,
    path::{Path, PathBuf},
    sync::Arc,
};

/// The folder in it where a program starts that is asked something outside every project. Nothing is ever put in it.
const EMPTY: &str = "empty";

#[derive(Clone, Debug)]
pub(crate) struct RunFolder(Arc<Path>);

impl RunFolder {
    pub fn of(data_dir: &Path) -> Self {
        let folder = data_dir.join("unimatrix-run");
        // Whole, since the programs that are given a path in it start in folders of their own.
        Self(std::path::absolute(&folder).unwrap_or(folder).into())
    }

    /// Clears out what is in it. Called as the Bridge Service starts, when no conversation uses any of it.
    pub fn clear(&self) {
        let Ok(entries) = std::fs::read_dir(&self.0) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let cleared = if entry.file_type().is_ok_and(|kind| kind.is_dir()) { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
            if let Err(error) = cleared {
                tracing::warn!("could not clear out {}: {error}", path.display());
            }
        }
    }

    /// The path for a file of this name in it.
    pub fn file(&self, name: &str) -> Result<PathBuf> {
        std::fs::create_dir_all(&self.0)?;
        // The data folder around it is closed already. Where its drive keeps no rights, that was said as it was opened.
        #[cfg(unix)]
        let _ = crate::drives::keep_private(&self.0);
        Ok(self.0.join(name))
    }

    /// The folder of this name in it, made if it isn't there.
    pub fn folder(&self, name: &str) -> Result<PathBuf> {
        let folder = self.file(name)?;
        std::fs::create_dir_all(&folder)?;
        Ok(folder)
    }

    /// Where a program starts that needs no project.
    pub fn empty(&self) -> Result<PathBuf> {
        self.folder(EMPTY)
    }
}
