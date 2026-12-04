use std::{path::Path, sync::OnceLock};

#[derive(Debug, Default, Clone, Copy)]
pub struct PathStatus {
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
    pub ignored: bool,
}

impl PathStatus {
    pub fn is_dirty(&self) -> bool {
        self.staged || self.unstaged
    }
}

/// A path resolved inside a git work tree, with lazily cached status and index lookups.
#[derive(Debug)]
pub struct WorktreePath {
    #[cfg(feature = "git")]
    workdir: std::path::PathBuf,
    /// Path relative to `workdir` with Unix `/` separators (empty for the worktree root).
    #[cfg(feature = "git")]
    rel: gix::bstr::BString,
    #[cfg(feature = "git")]
    is_dir: bool,
    status: OnceLock<PathStatus>,
    tracked: OnceLock<bool>,
}

#[cfg(feature = "git")]
fn canonicalize_without_leaf(path: &Path) -> std::path::PathBuf {
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        return canon_parent.join(name);
    }
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

impl WorktreePath {
    /// Discover the git work tree containing `path`, excluding `.git` itself
    /// (directory or gitdir file) and anything inside it.
    pub fn discover(path: &Path) -> Option<Self> {
        #[cfg(feature = "git")]
        {
            let is_dir = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
            let dir = if is_dir {
                path
            } else {
                path.parent().unwrap_or(path)
            };
            let (git_path, _) = gix::discover::upwards(dir).ok()?;
            let (git_dir, Some(workdir)) = git_path.into_repository_and_work_tree_directories()
            else {
                return None;
            };
            let canon_work = std::fs::canonicalize(&workdir).ok()?;
            let canon_git = std::fs::canonicalize(&git_dir).ok();
            let canon_path = canonicalize_without_leaf(path);

            if let Some(git_dir) = &canon_git
                && canon_path.starts_with(git_dir)
            {
                return None;
            }
            let rel = canon_path.strip_prefix(&canon_work).ok()?;
            if rel.components().any(|c| c.as_os_str() == ".git") {
                return None;
            }
            let rel = gix::path::to_unix_separators_on_windows(gix::path::into_bstr(rel).ok()?)
                .into_owned();
            Some(Self {
                workdir: canon_work,
                rel,
                is_dir,
                status: OnceLock::new(),
                tracked: OnceLock::new(),
            })
        }
        #[cfg(not(feature = "git"))]
        {
            let _ = path;
            None
        }
    }

    pub fn status(&self) -> PathStatus {
        *self.status.get_or_init(|| {
            #[cfg(feature = "git")]
            {
                let Ok(repo) = gix::open(&self.workdir) else {
                    return PathStatus::default();
                };
                let patterns = if self.rel.is_empty() {
                    Vec::new()
                } else {
                    let mut spec = gix::bstr::BString::from(":(literal)");
                    spec.extend_from_slice(&self.rel);
                    vec![spec]
                };
                let Ok(platform) = repo.status(gix::progress::Discard) else {
                    return PathStatus::default();
                };
                let Ok(iter) = platform
                    .dirwalk_options(|opts| {
                        opts.emit_ignored(Some(gix::dir::walk::EmissionMode::CollapseDirectory))
                            .emit_untracked(gix::dir::walk::EmissionMode::CollapseDirectory)
                    })
                    .into_iter(patterns)
                else {
                    return PathStatus::default();
                };
                let mut status = PathStatus::default();
                for item in iter.flatten() {
                    match item {
                        gix::status::Item::TreeIndex(_) => status.staged = true,
                        gix::status::Item::IndexWorktree(iw) => match iw {
                            gix::status::index_worktree::Item::Modification { .. }
                            | gix::status::index_worktree::Item::Rewrite { .. } => {
                                status.unstaged = true;
                            }
                            gix::status::index_worktree::Item::DirectoryContents {
                                entry, ..
                            } => match entry.status {
                                gix::dir::entry::Status::Untracked => status.untracked = true,
                                gix::dir::entry::Status::Ignored(_) => status.ignored = true,
                                _ => {}
                            },
                        },
                    }
                    if status.staged && status.unstaged && status.untracked && status.ignored {
                        break;
                    }
                }
                status
            }
            #[cfg(not(feature = "git"))]
            {
                PathStatus::default()
            }
        })
    }

    pub fn is_tracked(&self) -> bool {
        *self.tracked.get_or_init(|| {
            #[cfg(feature = "git")]
            {
                let Ok(repo) = gix::open(&self.workdir) else {
                    return false;
                };
                let Ok(index) = repo.index_or_empty() else {
                    return false;
                };
                if self.is_dir {
                    if self.rel.is_empty() {
                        return !index.entries().is_empty();
                    }
                    let mut prefix = self.rel.clone();
                    prefix.push(b'/');
                    return index
                        .prefixed_entries(prefix.as_ref())
                        .is_some_and(|entries| !entries.is_empty());
                }
                index.entry_by_path(self.rel.as_ref()).is_some()
            }
            #[cfg(not(feature = "git"))]
            {
                false
            }
        })
    }
}

#[cfg(all(test, feature = "git"))]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn worktree_discovery_and_status_states() {
        if !cba::broc::has("git") {
            return;
        }
        let dir = tempdir().unwrap();
        let root = dir.path();
        let run_git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(root)
                .args(args)
                .env("GIT_AUTHOR_NAME", "test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?} failed");
        };

        // Outside any repo
        assert!(WorktreePath::discover(root).is_none());

        run_git(&["init", "-q"]);
        fs::write(root.join(".gitignore"), "*.ign\nign_dir/\n").unwrap();
        fs::write(root.join("clean.txt"), "v1\n").unwrap();
        fs::write(root.join("unstaged.txt"), "v1\n").unwrap();
        fs::write(root.join("staged.txt"), "v1\n").unwrap();
        run_git(&[
            "add",
            ".gitignore",
            "clean.txt",
            "unstaged.txt",
            "staged.txt",
        ]);
        run_git(&["commit", "-q", "-m", "init"]);

        fs::write(root.join("unstaged.txt"), "v2\n").unwrap();
        fs::write(root.join("staged.txt"), "v2\n").unwrap();
        run_git(&["add", "staged.txt"]);
        fs::write(root.join("untracked.txt"), "new\n").unwrap();
        fs::write(root.join("skip.ign"), "ignored\n").unwrap();
        fs::create_dir(root.join("ign_dir")).unwrap();
        fs::write(root.join("ign_dir/inner.txt"), "ignored\n").unwrap();

        let clean = WorktreePath::discover(&root.join("clean.txt")).unwrap();
        assert!(clean.is_tracked());
        let s = clean.status();
        assert!(!s.staged && !s.unstaged && !s.untracked && !s.ignored);

        let unstaged = WorktreePath::discover(&root.join("unstaged.txt")).unwrap();
        assert!(unstaged.is_tracked());
        let s = unstaged.status();
        assert!(s.unstaged && !s.staged);

        let staged = WorktreePath::discover(&root.join("staged.txt")).unwrap();
        assert!(staged.is_tracked());
        let s = staged.status();
        assert!(s.staged && !s.unstaged);

        let untracked = WorktreePath::discover(&root.join("untracked.txt")).unwrap();
        assert!(!untracked.is_tracked());
        let s = untracked.status();
        assert!(s.untracked && !s.staged && !s.unstaged);

        let ignored = WorktreePath::discover(&root.join("skip.ign")).unwrap();
        assert!(!ignored.is_tracked());
        assert!(ignored.status().ignored);

        let ign_dir = WorktreePath::discover(&root.join("ign_dir")).unwrap();
        assert!(ign_dir.status().ignored);

        let ign_inner = WorktreePath::discover(&root.join("ign_dir/inner.txt")).unwrap();
        assert!(ign_inner.status().ignored);

        #[cfg(unix)]
        {
            let outside = tempdir().unwrap();
            let outside_file = outside.path().join("ext.txt");
            fs::write(&outside_file, "ext\n").unwrap();
            let link = root.join("ext_link");
            std::os::unix::fs::symlink(&outside_file, &link).unwrap();
            let wt = WorktreePath::discover(&link).unwrap();
            assert!(wt.status().untracked);

            let internal_link = root.join("to_unstaged");
            std::os::unix::fs::symlink(root.join("unstaged.txt"), &internal_link).unwrap();
            let wt = WorktreePath::discover(&internal_link).unwrap();
            assert!(wt.status().untracked);
            assert!(!wt.is_tracked());
        }

        assert!(WorktreePath::discover(&root.join(".git")).is_none());
    }
}
