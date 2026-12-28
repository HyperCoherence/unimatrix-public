//! The version every UniMatrix program is built as.
//!
//! The release, such as `0.2`, is set in `[workspace.package]` in the
//! workspace's `Cargo.toml`. The last part of the number counts the commits
//! since then, so every build has its own, higher number (`build.rs`,
//! `packaging/version.sh`). In the public repository a file named `VERSION`
//! says it instead. The commit names the build exactly.

/// The version number, such as `0.2.14`.
pub const NUMBER: &str = env!("UNIMATRIX_NUMBER");

/// The commit the build was made from, when it was known.
pub const COMMIT: Option<&str> = option_env!("UNIMATRIX_COMMIT");

/// The version as every program shows it: `0.2.14 (1a2b3c4)`, or `0.2.14` when
/// the commit is not known. Apps, machines and the Task Hub tell each other this.
pub fn version() -> String {
    match COMMIT {
        Some(commit) => format!("{NUMBER} ({commit})"),
        None => NUMBER.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_is_the_release_and_a_build_number() {
        let parts: Vec<&str> = NUMBER.split('.').collect();
        assert_eq!(parts.len(), 3, "{NUMBER}");
        assert!(parts.iter().all(|part| part.parse::<u32>().is_ok()), "{NUMBER}");
        assert_eq!(&parts[..2], &[env!("CARGO_PKG_VERSION_MAJOR"), env!("CARGO_PKG_VERSION_MINOR")]);
        assert!(version().starts_with(NUMBER));
        assert_eq!(version().contains('('), COMMIT.is_some());
    }
}
