use std::{
    ffi::{OsStr, OsString},
    fmt,
    path::{Path, PathBuf},
};

use cba::{bath::PathExt, define_restricted_wrapper};

use crate::cli::paths;

define_restricted_wrapper!(
    /// Absolute path in which all components are [`std::path::Component::Normal`]
    #[derive(Eq, Clone, Hash)]
    AbsPath: PathBuf
);

impl AbsPath {
    /// Normalize + resolve paths relative to cwd
    pub fn new(path: impl Into<PathBuf>) -> Self {
        let path = path.into().abs(paths::__cwd());
        Self(path)
    }

    pub fn initial() -> Self {
        Self::new_unchecked(paths::__cwd())
    }

    /// Normalize + resolve paths relative to cwd
    pub fn new_canonical(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let path = match path.canonicalize_() {
            Ok(p) => p,
            Err(_) => path.abs(paths::__cwd()),
        };

        Self(path)
    }

    pub fn new_unchecked(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        match path.simplify() {
            std::borrow::Cow::Borrowed(s) if s.as_os_str().len() == path.as_os_str().len() => {
                Self(path)
            }
            std::borrow::Cow::Borrowed(s) => Self(s.to_path_buf()),
            std::borrow::Cow::Owned(p) => Self(p),
        }
    }

    pub fn to_os_string(&self) -> OsString {
        self.0.clone().into_os_string()
    }

    pub const fn empty() -> Self {
        Self(PathBuf::new())
    }

    /// Since AbsPath is normalized, parent only fails if on root, in which case the sensible fallback is itself
    pub fn _parent(&self) -> AbsPath {
        Path::parent(self)
            .map(AbsPath::new_unchecked)
            .unwrap_or(self.clone())
    }

    // if we wanted to resolve symlinks before db, we could add this at Entry::new and bump
    pub fn canonicalized(self) -> Self {
        self.0
            .canonicalize_()
            .ok()
            .map(Self)
            .unwrap_or_else(|| Self::new_unchecked(self.0))
    }
}

impl From<AbsPath> for OsString {
    fn from(val: AbsPath) -> Self {
        val.0.into_os_string()
    }
}

impl AsRef<Path> for AbsPath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<OsStr> for AbsPath {
    fn as_ref(&self) -> &OsStr {
        self.0.as_ref()
    }
}

impl fmt::Display for AbsPath {
    fn fmt(
        &self,
        f: &mut fmt::Formatter<'_>,
    ) -> fmt::Result {
        self.0.display().fmt(f)
    }
}

// ------------- OSSTRINGWRAPPER

define_restricted_wrapper!(
    #[derive(Eq, Clone, Hash)]
    OsStringWrapper: OsString = OsString::new()
);
impl From<OsString> for OsStringWrapper {
    fn from(c: OsString) -> Self {
        Self(c)
    }
}
impl From<&str> for OsStringWrapper {
    fn from(c: &str) -> Self {
        Self(c.into())
    }
}

impl From<PathBuf> for OsStringWrapper {
    fn from(c: PathBuf) -> Self {
        Self(c.into())
    }
}
impl OsStringWrapper {
    pub fn as_maybe_realpath(&self) -> Option<&Path> {
        (!self.is_empty()).then(|| Path::new(&self.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_canonical_does_not_keep_verbatim_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let canon = AbsPath::new_canonical(dir.path());
        let s = canon.to_string_lossy();
        assert!(
            !s.starts_with(r"\\?\"),
            "unexpected verbatim prefix in canonical path: {s}"
        );

        let canon2 = AbsPath::new(dir.path()).canonicalized();
        assert_eq!(canon, canon2);
    }

    #[cfg(windows)]
    #[test]
    fn new_simplifies_verbatim_disk_path() {
        let p = AbsPath::new(r"\\?\C:\Users\example\project");
        assert_eq!(p.as_path(), Path::new(r"C:\Users\example\project"));
    }

    #[cfg(windows)]
    #[test]
    fn new_unchecked_simplifies_and_uppercases_drive() {
        let p = AbsPath::new_unchecked(r"\\?\d:\Users\example\project");
        assert_eq!(p.as_path(), Path::new(r"D:\Users\example\project"));

        let p2 = AbsPath::new_unchecked(r"c:\Users\example");
        assert_eq!(p2.as_path(), Path::new(r"C:\Users\example"));
    }
}
