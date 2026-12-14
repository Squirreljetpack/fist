use std::{ffi::OsString, path::Path, str::FromStr, sync::OnceLock};

use globset::{Glob as GlobBuilder, GlobMatcher};

use cba::{broc::has, bs::permissions, wbog};

use fist_types::{categories::FileCategory, filetypes::FileType};

use crate::{
    abspath::AbsPath,
    git::WorktreePath,
    lessfilter::{
        Categories, InferMode, LessfilterSettings, MimeString,
        mime_helpers::{Myme, is_text_file},
        rule_matcher::{DefaultScore, Score, Test},
    },
};

/// compiled GlobMatcher
pub type Glob = GlobMatcher;

/// Appearing on the right of the [`super::RuleMatcher`], this is tested against a path to produce a [`super::rule_matcher::Score`]
#[derive(Debug, Clone)]
pub struct FileRule {
    pub kind: FileRuleKind,
    pub invert: bool,
}

impl From<FileRuleKind> for FileRule {
    fn from(kind: FileRuleKind) -> Self {
        Self {
            kind,
            invert: false,
        }
    }
}

#[derive(Debug, Clone)]
pub enum FileRuleKind {
    /// Matches the file's full path
    /// Priority: 100
    Glob {
        /// The original pattern, kept for lossless round-trip serialization.
        pattern: String,
        matcher: Glob,
    }, // since we have ext, this is probably used to define filters on custom paths
    /// Matches extension (e.g. "rs")
    /// Priority: 1
    Ext(String),
    /// Matches if the name of any child in the dir matches this glob
    /// Priority: 50
    Child {
        /// The original pattern, kept for lossless round-trip serialization.
        pattern: String,
        matcher: Glob,
    }, // Higher than Mime [ Directory, _ ]
    /// [type, subtype], e.g. ["image", "png"]
    /// Priority: [10, 20]
    ///
    /// # Special cases
    /// [Text, _]: also haves charset
    /// [_, x-elf]: tries to read file headers
    Mime(MimeString), // Higher than ext

    /// If the given key is the name of a [`FileCategory`], checks if the file matches it.
    /// Otherwise, check if the file's mime is contained in the user-defined [`Categories`] table under the given key.
    Cat(String), // Higher than ext
    /// True if the specified program doesn't exist.
    /// Parsed with invert from have:prog.
    /// Score modifiers should not be set on this rule!
    Have(String), // The default score has the effect: have:x -> NotHave -> Min(0). !have:x -> has x -> Min(0).

    /// Graphical session of the process: `session` (any), `session:wayland`
    /// or `session:x11`.
    Session(Session),
    /// A variable of the process environment: `env:NAME` requires a non-empty
    /// value, `env:NAME=value` an exact one.
    Env(EnvRule),

    /// Matches the size of a regular file in bytes, see [`SizeRule`].
    Size(SizeRule),

    /// Check if the file matches a known [`FileType`]
    /// A few additional broad file types are supported:
    /// - Text
    FileType(OverloadedFileType),
    /// Platform-specific application bundle/launcher/executable.
    Application,
    /// Always matches; parsed from the string `"*"`.
    Any,
    /// Git repository or path-status predicate: bare `"git"` checks whether
    /// the path is inside a git work tree; `"git:<state>"` checks path status.
    Git(GitRule),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitRule {
    /// Inside a git work tree (`git`).
    Repo,
    /// Tracked in the git index (`git:tracked`).
    Tracked,
    /// Tracked with staged or unstaged changes (`git:dirty`).
    Dirty,
    /// Staged changes in the index vs HEAD (`git:staged`).
    Staged,
    /// Unstaged changes in the working tree vs index (`git:unstaged`).
    Unstaged,
    /// Untracked and not ignored (`git:untracked`).
    Untracked,
    /// Ignored by git (`git:ignored`).
    Ignored,
}

/// A file-size predicate in bytes, parsed from `size:<spec>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeRule {
    /// `size:<n`
    Less(u64),
    /// `size:>n`
    Greater(u64),
}

impl SizeRule {
    fn passes(
        self,
        size: u64,
    ) -> bool {
        match self {
            SizeRule::Less(n) => size < n,
            SizeRule::Greater(n) => size > n,
        }
    }

    fn parse(s: &str) -> Result<Self, ParseFileRuleError> {
        let (greater, n) = if let Some(n) = s.strip_prefix('>') {
            (true, n)
        } else if let Some(n) = s.strip_prefix('<') {
            (false, n)
        } else {
            return Err(ParseFileRuleError::InvalidSize(s.to_string()));
        };
        let n = n
            .parse::<u64>()
            .map_err(|_| ParseFileRuleError::InvalidSize(s.to_string()))?;
        Ok(if greater {
            SizeRule::Greater(n)
        } else {
            SizeRule::Less(n)
        })
    }
}

impl std::fmt::Display for SizeRule {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        match self {
            SizeRule::Less(n) => write!(f, "<{n}"),
            SizeRule::Greater(n) => write!(f, ">{n}"),
        }
    }
}

/// The graphical session the process runs in, read from the environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    /// A graphical session of any kind: Wayland, X11, or the desktop of
    /// macOS and Windows.
    Any,
    /// A Wayland compositor (`WAYLAND_DISPLAY`).
    Wayland,
    /// A plain X11 server (`DISPLAY` without a Wayland compositor).
    X11,
}

impl Session {
    fn active(self) -> bool {
        match self {
            Session::Wayland => env_nonempty("WAYLAND_DISPLAY"),
            Session::X11 => !env_nonempty("WAYLAND_DISPLAY") && env_nonempty("DISPLAY"),
            // macOS and Windows desktops are always reachable; XWayland alone
            // does not make a Wayland session an X11 one.
            Session::Any => {
                cfg!(any(target_os = "macos", target_os = "windows"))
                    || Self::Wayland.active()
                    || Self::X11.active()
            }
        }
    }
}

/// An environment variable predicate, see [`FileRuleKind::Env`].
#[derive(Debug, Clone)]
pub struct EnvRule {
    pub name: String,
    /// Required value; `None` accepts any non-empty one.
    pub value: Option<String>,
}

impl EnvRule {
    fn passes(&self) -> bool {
        match &self.value {
            None => env_nonempty(&self.name),
            Some(required) => std::env::var(&self.name).is_ok_and(|v| v == *required),
        }
    }
}

fn env_nonempty(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

/// Overloads FileType to add a Text variant, which is matched on all native text (utf-8/utf-16).
#[derive(Debug, Clone)]
pub enum OverloadedFileType {
    Ft(FileType),
    Text,
}

/// This is the [`super::rule_matcher::Test::Context`] for a path
#[derive(Debug)]
pub struct FileData<'a> {
    pub path: AbsPath,
    infer: InferMode,
    pub categories: &'a Categories,
    ft: OnceLock<FileType>,
    mime: OnceLock<Myme>,
    permissions: OnceLock<[bool; 3]>,
    children: OnceLock<Vec<OsString>>,
    is_text: OnceLock<bool>,
    size: OnceLock<Option<u64>>,
    git: OnceLock<Option<WorktreePath>>,
}

impl<'a> FileData<'a> {
    pub fn new(
        path: AbsPath,
        settings: &LessfilterSettings,
        categories: &'a Categories,
    ) -> Self {
        Self {
            path,
            infer: settings.infer,
            categories,
            ft: OnceLock::new(),
            mime: OnceLock::new(),
            permissions: OnceLock::new(),
            children: OnceLock::new(),
            is_text: OnceLock::new(),
            size: OnceLock::new(),
            git: OnceLock::new(),
        }
    }

    pub fn ft(&self) -> FileType {
        *self.ft.get_or_init(|| FileType::get(&self.path))
    }

    pub fn mime(&self) -> &Myme {
        self.mime.get_or_init(|| {
            if matches!(
                self.ft(),
                FileType::File | FileType::Directory | FileType::Executable | FileType::Symlink
            ) {
                Myme::from_path(&self.path, self.infer)
            } else {
                Myme::default()
            }
        })
    }

    /// `[read, write, execute]`
    pub fn permissions(&self) -> [bool; 3] {
        *self.permissions.get_or_init(|| permissions(&self.path))
    }

    /// for [`FileRuleKind::Child`]
    fn children_names(&self) -> &[OsString] {
        self.children
            .get_or_init(|| {
                let dir = if self.path.is_dir() {
                    self.path.as_path()
                } else {
                    self.path.parent().unwrap_or(&self.path)
                };
                std::fs::read_dir(dir)
                    .ok()
                    .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name()).collect())
                    .unwrap_or_default()
            })
            .as_slice()
    }

    fn is_text(&self) -> bool {
        *self.is_text.get_or_init(|| {
            self.mime().kind.as_ref().is_some_and(|x| x.is_text()) || is_text_file(&self.path)
        })
    }

    /// Size of the target in bytes for [`FileRuleKind::Size`].
    ///
    /// `None` when the target is not a regular file (directories report their
    /// entry size) or cannot be stat'ed.
    pub fn size(&self) -> Option<u64> {
        *self.size.get_or_init(|| {
            let meta = std::fs::metadata(&self.path).ok()?;
            meta.is_file().then_some(meta.len())
        })
    }

    fn git(&self) -> Option<&WorktreePath> {
        self.git
            .get_or_init(|| WorktreePath::discover(&self.path))
            .as_ref()
    }
}

impl Test<Path> for FileRule {
    type Context<'a> = FileData<'a>;

    fn passes(
        &self,
        item: &Path,
        data: &FileData,
    ) -> bool {
        let ok = match &self.kind {
            FileRuleKind::Glob { matcher, .. } => matcher.is_match(&data.path),

            FileRuleKind::Ext(target_ext) => {
                if let Some(e) = item.extension().and_then(|e| e.to_str()) {
                    e.eq_ignore_ascii_case(target_ext)
                } else {
                    target_ext.is_empty()
                }
            }

            FileRuleKind::Mime(mime_) => {
                if let Some(mime) = &data.mime().mime {
                    mime_.matches_type(mime.type_().as_str())
                        && mime_.matches_subtype(mime.subtype().as_str())
                } else {
                    mime_.matches_any()
                }
            }

            FileRuleKind::Cat(s) => {
                let data_mime = data.mime();
                if let Ok(kind) = s.parse::<FileCategory>() {
                    return data_mime.kind == Some(kind);
                };

                let Myme {
                    mime: Some(mime), ..
                } = data_mime
                else {
                    return false;
                };

                if let Some(mimes) = data.categories.get(s) {
                    mimes.iter().any(|m| m.equal(mime))
                } else {
                    wbog!("Invalid file rule: No category named {s}.");
                    false
                }
            }

            FileRuleKind::Child { matcher, .. } => data
                .children_names()
                .iter()
                .any(|child| matcher.is_match(child)),

            FileRuleKind::FileType(ft) => match ft {
                OverloadedFileType::Ft(ft) => *ft == data.ft(),
                OverloadedFileType::Text => data.is_text(),
            },

            FileRuleKind::Application => is_application_path(item),

            FileRuleKind::Have(cmd) => has(cmd),

            FileRuleKind::Session(session) => session.active(),

            FileRuleKind::Env(env) => env.passes(),

            FileRuleKind::Size(size_rule) => data.size().is_some_and(|size| size_rule.passes(size)),

            FileRuleKind::Any => true,

            FileRuleKind::Git(git_rule) => match git_rule {
                GitRule::Repo => data.git().is_some(),
                GitRule::Tracked => data.git().is_some_and(WorktreePath::is_tracked),
                GitRule::Dirty => data.git().is_some_and(|w| w.status().is_dirty()),
                GitRule::Staged => data.git().is_some_and(|w| w.status().staged),
                GitRule::Unstaged => data.git().is_some_and(|w| w.status().unstaged),
                GitRule::Untracked => data.git().is_some_and(|w| w.status().untracked),
                GitRule::Ignored => data.git().is_some_and(|w| w.status().ignored),
            },
        };
        if ok {
            log::trace!("{self:?} passed")
        }

        if self.invert { !ok } else { ok }
    }
}

impl DefaultScore for FileRule {
    fn default_score(&self) -> Score {
        match &self.kind {
            FileRuleKind::Glob { .. } => Score::Max(50),
            FileRuleKind::Child { .. } => Score::Max(50),
            FileRuleKind::Ext(_) => Score::Max(30),
            FileRuleKind::Mime(_) => Score::Max(20),
            FileRuleKind::Cat(_) => Score::Max(20),
            FileRuleKind::Have(_) => Score::Req,
            FileRuleKind::Session(_) => Score::Req,
            FileRuleKind::Env(_) => Score::Req,
            FileRuleKind::Size(_) => Score::Max(1),
            FileRuleKind::FileType(_) => Score::Req,
            FileRuleKind::Application => Score::Max(60),
            FileRuleKind::Any => Score::Max(0),
            FileRuleKind::Git(_) => Score::Req,
        }
    }
}

impl FileRule {
    /// Whether the rule is decided by the host rather than the path and fails
    /// there, so no target can ever pass it in this process.
    pub(crate) fn fails_here(&self) -> bool {
        self.kind.host_verdict().is_some_and(|ok| ok == self.invert)
    }
}

impl FileRuleKind {
    /// The verdict of a rule that depends on the host, independent of the
    /// path; `None` for path rules.
    fn host_verdict(&self) -> Option<bool> {
        Some(match self {
            FileRuleKind::Have(cmd) => has(cmd),
            FileRuleKind::Session(session) => session.active(),
            FileRuleKind::Env(env) => env.passes(),
            _ => return None,
        })
    }
}

pub fn is_application_path(path: &Path) -> bool {
    if cfg!(target_os = "macos") {
        return path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".app") || name.ends_with(".Application"));
    }

    if cfg!(target_os = "linux") {
        return path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(".desktop") || name.ends_with(".AppImage"));
    }

    if cfg!(target_os = "windows") {
        return path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    }

    false
}
// -------------- PARSING --------------------

#[derive(Debug, thiserror::Error)]
pub enum ParseFileRuleError {
    #[error("invalid file rule prefix: {0}")]
    InvalidPrefix(String),

    #[error("missing file rule prefix")]
    MissingPrefix,

    #[error("invalid mime specifier (expected type/subtype)")]
    InvalidMime,

    #[error("invalid filetype specifier: {0}")]
    InvalidFileType(#[from] strum::ParseError),

    #[error("invalid git rule specifier: {0}")]
    InvalidGitRule(String),

    #[error("invalid session specifier: {0}")]
    InvalidSession(String),

    #[error("an env rule needs a variable name")]
    InvalidEnv,

    #[error("invalid size specifier (bytes: <n, >n): {0}")]
    InvalidSize(String),

    #[error(transparent)]
    InvalidGlob(#[from] globset::Error),
}

impl FromStr for FileRule {
    type Err = ParseFileRuleError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (invert, s) = match s.strip_prefix('!') {
            Some(rest) => (true, rest),
            None => (false, s),
        };

        let Some((kind, rest)) = s.split_once(':') else {
            return if let Some(s) = s.strip_prefix('.') {
                let kind = FileRuleKind::Ext(s.to_string());
                Ok(FileRule { kind, invert })
            } else if s == "*" {
                let kind = FileRuleKind::Any;
                Ok(FileRule { kind, invert })
            } else if s.eq_ignore_ascii_case("git") {
                let kind = FileRuleKind::Git(GitRule::Repo);
                Ok(FileRule { kind, invert })
            } else if s.eq_ignore_ascii_case("application") || s.eq_ignore_ascii_case("app") {
                let kind = FileRuleKind::Application;
                Ok(FileRule { kind, invert })
            } else if s.eq_ignore_ascii_case("session") {
                let kind = FileRuleKind::Session(Session::Any);
                Ok(FileRule { kind, invert })
            } else if let Ok(mime) = s.parse() {
                let kind = FileRuleKind::Mime(mime);
                Ok(FileRule { kind, invert })
            } else {
                Err(ParseFileRuleError::InvalidPrefix(s.to_string()))
            };
        };

        let kind = match kind {
            "glob" => FileRuleKind::Glob {
                pattern: rest.to_string(),
                matcher: GlobBuilder::new(rest)?.compile_matcher(),
            },
            "child" => FileRuleKind::Child {
                pattern: rest.to_string(),
                matcher: GlobBuilder::new(rest)?.compile_matcher(),
            },
            "ext" => FileRuleKind::Ext(rest.to_string()),
            "mime" => FileRuleKind::Mime(rest.parse()?),
            "have" => {
                return Ok(FileRule {
                    kind: FileRuleKind::Have(rest.to_string()),
                    invert,
                });
            }
            "session" => {
                let session = match rest {
                    "any" => Session::Any,
                    "wayland" => Session::Wayland,
                    "x11" => Session::X11,
                    _ => return Err(ParseFileRuleError::InvalidSession(rest.to_string())),
                };
                return Ok(FileRule {
                    kind: FileRuleKind::Session(session),
                    invert,
                });
            }
            "env" => {
                let (name, value) = match rest.split_once('=') {
                    Some((name, value)) => (name, Some(value.to_string())),
                    None => (rest, None),
                };
                if name.is_empty() {
                    return Err(ParseFileRuleError::InvalidEnv);
                }
                return Ok(FileRule {
                    kind: FileRuleKind::Env(EnvRule {
                        name: name.to_string(),
                        value,
                    }),
                    invert,
                });
            }
            "size" => {
                return Ok(FileRule {
                    kind: FileRuleKind::Size(SizeRule::parse(rest)?),
                    invert,
                });
            }
            "cat" | "category" => {
                return Ok(FileRule {
                    kind: FileRuleKind::Cat(rest.to_string()),
                    invert,
                });
            }
            "type" => {
                let ft = match rest {
                    "text" => OverloadedFileType::Text,
                    _ => OverloadedFileType::Ft(rest.parse()?),
                };
                return Ok(FileRule {
                    kind: FileRuleKind::FileType(ft),
                    invert,
                });
            }
            "git" => {
                let git_rule = match rest {
                    "tracked" => GitRule::Tracked,
                    "dirty" => GitRule::Dirty,
                    "staged" => GitRule::Staged,
                    "unstaged" => GitRule::Unstaged,
                    "untracked" => GitRule::Untracked,
                    "ignored" => GitRule::Ignored,
                    _ => return Err(ParseFileRuleError::InvalidGitRule(rest.to_string())),
                };
                return Ok(FileRule {
                    kind: FileRuleKind::Git(git_rule),
                    invert,
                });
            }
            _ => return Err(ParseFileRuleError::InvalidPrefix(kind.to_string())),
        };

        Ok(FileRule { kind, invert })
    }
}

impl std::fmt::Display for FileRule {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        let invert = if self.invert { "!" } else { "" };
        match &self.kind {
            FileRuleKind::Glob { pattern, .. } => write!(f, "{invert}glob:{pattern}"),
            FileRuleKind::Ext(e) => write!(f, "{invert}ext:{e}"),
            FileRuleKind::Child { pattern, .. } => write!(f, "{invert}child:{pattern}"),
            FileRuleKind::Mime(m) => write!(f, "{invert}mime:{m}"),
            FileRuleKind::Cat(c) => write!(f, "{invert}cat:{c}"),
            FileRuleKind::Have(h) => write!(f, "{invert}have:{h}"),
            FileRuleKind::Session(Session::Any) => write!(f, "{invert}session"),
            FileRuleKind::Session(Session::Wayland) => write!(f, "{invert}session:wayland"),
            FileRuleKind::Session(Session::X11) => write!(f, "{invert}session:x11"),
            FileRuleKind::Env(EnvRule { name, value: None }) => write!(f, "{invert}env:{name}"),
            FileRuleKind::Env(EnvRule {
                name,
                value: Some(value),
            }) => write!(f, "{invert}env:{name}={value}"),
            FileRuleKind::Size(size_rule) => write!(f, "{invert}size:{size_rule}"),
            FileRuleKind::FileType(ft) => write!(f, "{invert}type:{ft}"),
            FileRuleKind::Application => write!(f, "{invert}application"),
            FileRuleKind::Any => write!(f, "{invert}*"),
            FileRuleKind::Git(GitRule::Repo) => write!(f, "{invert}git"),
            FileRuleKind::Git(GitRule::Tracked) => write!(f, "{invert}git:tracked"),
            FileRuleKind::Git(GitRule::Dirty) => write!(f, "{invert}git:dirty"),
            FileRuleKind::Git(GitRule::Staged) => write!(f, "{invert}git:staged"),
            FileRuleKind::Git(GitRule::Unstaged) => write!(f, "{invert}git:unstaged"),
            FileRuleKind::Git(GitRule::Untracked) => write!(f, "{invert}git:untracked"),
            FileRuleKind::Git(GitRule::Ignored) => write!(f, "{invert}git:ignored"),
        }
    }
}

impl std::fmt::Display for OverloadedFileType {
    fn fmt(
        &self,
        f: &mut std::fmt::Formatter<'_>,
    ) -> std::fmt::Result {
        match self {
            Self::Ft(ft) => write!(f, "{ft}"),
            Self::Text => write!(f, "text"),
        }
    }
}

// -------------- SERDE ----------------

use serde::{Deserialize, Deserializer, Serialize, Serializer};

impl Serialize for FileRule {
    fn serialize<S>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for FileRule {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lessfilter::{Categories, InferMode, LessfilterSettings};
    use std::fs::{self, File};
    use std::io::Write;
    use tempfile::tempdir;

    fn rule(s: &str) -> FileRule {
        s.parse().expect("rule should parse")
    }

    /// FileData for `path` with default settings and no custom categories.
    fn file_data<'a>(
        path: &Path,
        categories: &'a Categories,
    ) -> FileData<'a> {
        FileData::new(
            AbsPath::new(path.to_path_buf()),
            &LessfilterSettings::default(),
            categories,
        )
    }

    #[test]
    fn invalid_rule_strings_are_rejected() {
        // type:file/type:directory are not strum serializes — only type:f,
        // type:d, ... parse (a regression test for the doc bug)
        for s in [
            "type:file",
            "type:directory",
            "mime:no-slash",
            "bogus:x",
            "type:",
            "not-a-rule",
            "session:bogus",
            "env:",
            "env:=value",
        ] {
            assert!(s.parse::<FileRule>().is_err(), "{s} should be rejected");
        }
    }

    #[test]
    fn file_type_rules_match_what_they_name() {
        let dir = tempdir().unwrap();
        let categories = Categories::default();

        let file = dir.path().join("note.txt");
        File::create(&file).unwrap().write_all(b"hello").unwrap();
        let data = file_data(&file, &categories);
        assert!(rule("type:f").passes(&file, &data));
        assert!(!rule("type:d").passes(&file, &data));
        assert!(!rule("type:l").passes(&file, &data));
        assert!(rule("type:text").passes(&file, &data));

        let data = file_data(dir.path(), &categories);
        assert!(rule("type:d").passes(dir.path(), &data));
        assert!(!rule("type:f").passes(dir.path(), &data));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let exe = dir.path().join("run.sh");
            File::create(&exe)
                .unwrap()
                .write_all(b"#!/bin/sh\n")
                .unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
            let data = file_data(&exe, &categories);
            // the executable bit classifies the file as type:x, not type:f
            assert!(rule("type:x").passes(&exe, &data));
            assert!(!rule("type:f").passes(&exe, &data));

            let link = dir.path().join("dir-link");
            std::os::unix::fs::symlink(dir.path(), &link).unwrap();
            let data = file_data(&link, &categories);
            assert!(rule("type:l").passes(&link, &data));
        }
    }

    #[test]
    fn ext_glob_and_child_rules() {
        let dir = tempdir().unwrap();
        let categories = Categories::default();

        let rs = dir.path().join("main.rs");
        File::create(&rs)
            .unwrap()
            .write_all(b"fn main() {}")
            .unwrap();
        let data = file_data(&rs, &categories);
        assert!(rule("ext:rs").passes(&rs, &data));
        assert!(!rule("ext:py").passes(&rs, &data));
        assert!(rule("glob:*.rs").passes(&rs, &data));
        assert!(!rule("glob:*.py").passes(&rs, &data));
        assert!(rule("!ext:py").passes(&rs, &data));
        assert!(rule("!glob:*.py").passes(&rs, &data));

        // child: a directory whose child matches the glob...
        let project = dir.path().join("project");
        fs::create_dir_all(project.join("src")).unwrap();
        let data = file_data(&project, &categories);
        assert!(rule("child:src").passes(&project, &data));

        // ...and for a file, the glob is matched against its siblings
        let readme = project.join("readme.md");
        File::create(&readme).unwrap().write_all(b"# hi").unwrap();
        let data = file_data(&readme, &categories);
        assert!(rule("child:src").passes(&readme, &data));
        assert!(!rule("child:dist").passes(&readme, &data));
    }

    #[test]
    fn size_rules_compare_bytes() {
        let dir = tempdir().unwrap();
        let categories = Categories::default();

        let small = dir.path().join("small.log");
        File::create(&small)
            .unwrap()
            .write_all(&[b'a'; 10])
            .unwrap();
        let data = file_data(&small, &categories);
        assert!(rule("size:>9").passes(&small, &data));
        assert!(!rule("size:>10").passes(&small, &data));
        assert!(rule("size:<11").passes(&small, &data));
        assert!(!rule("size:<10").passes(&small, &data));
        assert!(rule("!size:>10").passes(&small, &data));

        // directories are not sized by their entry length
        let data = file_data(dir.path(), &categories);
        assert!(!rule("size:<4096").passes(dir.path(), &data));

        for s in ["size:10", "size:>1k", "size:", "size:<=10", "size:>"] {
            assert!(s.parse::<FileRule>().is_err(), "{s} should be rejected");
        }
        for s in ["size:>10", "size:<10"] {
            assert_eq!(rule(s).to_string(), s);
        }
    }

    #[test]
    fn mime_rules_match_by_magic_and_extension() {
        let dir = tempdir().unwrap();
        let categories = Categories::default();

        // a real png header is detected from content (FileFormat mode)
        let png = dir.path().join("magic.png");
        File::create(&png)
            .unwrap()
            .write_all(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A])
            .unwrap();
        let data = file_data(&png, &categories);
        assert!(rule("mime:image/png").passes(&png, &data));
        assert!(rule("mime:image/*").passes(&png, &data));

        // Guess mode: an empty file with a known extension falls back to
        // the extension-based guess (FileFormat mode would classify it as
        // application/octet-stream, having no content to inspect)
        let empty = dir.path().join("empty.png");
        File::create(&empty).unwrap();
        let settings = LessfilterSettings {
            infer: InferMode::Guess,
            ..Default::default()
        };
        let data = FileData::new(AbsPath::new(empty.clone()), &settings, &categories);
        assert!(rule("mime:image/png").passes(&empty, &data));

        // mime:image/* is a wildcard: the type must match, the subtype may differ
        let txt = dir.path().join("note.txt");
        File::create(&txt).unwrap().write_all(b"hello").unwrap();
        let data = file_data(&txt, &categories);
        assert!(!rule("mime:image/*").passes(&txt, &data));
        assert!(rule("mime:text/*").passes(&txt, &data));
    }

    #[test]
    fn env_rule_matches_the_environment_and_roundtrips() {
        let dir = tempdir().unwrap();
        let categories = Categories::default();
        let path = dir.path();
        let data = file_data(path, &categories);

        // `PATH` is always set, and its value is not the literal below
        assert!(rule("env:PATH").passes(path, &data));
        assert!(!rule("!env:PATH").passes(path, &data));
        assert!(!rule("env:PATH=/fist/no-such-path").passes(path, &data));
        assert!(!rule("env:FIST_DEFINITELY_UNSET_XYZ").passes(path, &data));

        for s in [
            "env:PATH",
            "env:NAME=some=value",
            "session",
            "session:wayland",
        ] {
            assert_eq!(rule(s).to_string(), s);
        }
    }

    #[test]
    fn have_rule_checks_program_existence() {
        let dir = tempdir().unwrap();
        let categories = Categories::default();
        let path = dir.path();
        let data = file_data(path, &categories);

        // `sh` is on every unix; the second name is not a real program
        #[cfg(unix)]
        assert!(rule("have:sh").passes(path, &data));
        assert!(!rule("have:definitely-not-a-real-program-xyz").passes(path, &data));
    }

    #[test]
    fn any_and_git_rules() {
        let dir = tempdir().unwrap();
        let categories = Categories::default();

        let file = dir.path().join("whatever.xyz");
        File::create(&file).unwrap().write_all(b"data").unwrap();
        let data = file_data(&file, &categories);
        assert!(rule("*").passes(&file, &data));
        assert!(!rule("!*").passes(&file, &data));

        // a plain tempdir is not a git work tree
        let data = file_data(dir.path(), &categories);
        assert!(!rule("git").passes(dir.path(), &data));

        // the repo root (where these tests run from) is one, when the checkout
        // includes `.git` (the windows harness runs without it)
        #[cfg(feature = "git")]
        {
            let repo = std::env::current_dir().unwrap();
            if fist_types::git::in_git_repo(Some(repo.clone())) {
                let data = file_data(&repo, &categories);
                assert!(rule("git").passes(&repo, &data));
            }
        }
    }
}
