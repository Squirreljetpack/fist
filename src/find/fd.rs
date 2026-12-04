use std::{
    collections::BTreeSet,
    ffi::OsString,
    path::{Path, PathBuf},
};

use cba::{vec_, wbog};

use crate::{config::FdConfig, lessfilter::LessfilterConfig};
use fist_types::{filetypes::FileTypeArg, filters::Visibility, git::VCS_DIRS};

// probably we can avoid clones + turn into const but this is easier
pub fn default_exclusions() -> Vec<String> {
    cfg_if::cfg_if! {
        if #[cfg(target_os = "macos")] {
            vec_![
            "*.app/Contents/",
            ".DS_Store",
            ".localized",
            ".cache",
            "~/Library",
            ]
        } else if #[cfg(target_os = "windows")] {
            vec_![
            "Thumbs.db",
            "desktop.ini",
            ".cache",
            ]
        } else if #[cfg(target_os = "linux")] {
            vec_![
            ".cache",
            ]
        } else {
            vec_![
            ".cache",
            ]
        }
    }
}

fn format_rooted_glob(
    rel: &Path,
    trailing_slash: bool,
) -> String {
    let mut s = String::from("/");
    let rel_str = rel.to_string_lossy();
    #[cfg(windows)]
    let rel_str = rel_str.replace('\\', "/");
    s.push_str(&rel_str);
    if trailing_slash && !s.ends_with('/') {
        s.push('/');
    }
    s
}

fn push_exclusion(
    ret: &mut Vec<OsString>,
    seen: &mut BTreeSet<String>,
    glob: String,
) {
    if seen.insert(glob.clone()) {
        ret.push("-E".into());
        ret.push(glob.into());
    }
}

pub fn build_fd_args(
    cwd: &Path,
    mut vis: Visibility,
    types: &[FileTypeArg],
    paths: &[OsString], // last element is the pattern
    fd_args: &[OsString],
    cfg: &FdConfig,
) -> Vec<OsString> {
    let mut ret = vec![];
    let mut no_ext = false;

    // Initialize extra args
    // Add base args and user/default args
    let mut extra_args: Vec<OsString> = cfg.base_args.iter().map(|s| s.into()).collect();

    if fd_args.is_empty() {
        extra_args.extend(cfg.default_args.iter().map(|s| s.into()));
    } else {
        extra_args.extend(fd_args.iter().cloned());
    }

    let full_path_pattern = extra_args.iter().any(|x| x == "--full-path" || x == "-p");
    let glob_pattern = extra_args.iter().any(|x| x == "--glob" || x == "-g");

    // add -t + -e
    for t in types {
        match t {
            FileTypeArg::Type(inner) => {
                ret.push("-t".into());
                ret.push(inner.to_string().into());
            }
            FileTypeArg::FileCategory(cat) => {
                for x in cat.exts() {
                    ret.push("-e".into());
                    ret.push(x.into());
                }
                // This wouldn't work because there is no --or filter
                // if matches!(cat, FileCategory::Text) {
                //     no_ext = true;
                // }
            }
            FileTypeArg::Ext(inner) => {
                ret.push("-e".into());
                ret.push(inner.into());
            }
            FileTypeArg::Group(grp) => {
                wbog!(
                    "Custom group '{grp}' was not resolved against the lessfilter config; skipping"
                );
            }
            FileTypeArg::NoExt => {
                no_ext = true;
            }
        }
    }

    if no_ext {
        if full_path_pattern || glob_pattern {
            wbog!("no_ext filtering is not supported with flags: --glob, --full-path, or -p");
        } else {
            ret.push("--and".into());
            ret.push("^[^.]+$".into()); // no extension
        }
    }

    // "smart" vis settings
    if vis.follow && !cfg.base_args.iter().any(|x| x == "--no-follow") {
        ret.push("--follow".into());
    }
    // auto-enable hidden on some patterns
    if !full_path_pattern && !vis.all() {
        if (glob_pattern
            && paths
                .last()
                .is_some_and(|s| s.to_string_lossy().starts_with('.')))
            || (!glob_pattern
                && paths
                    .last()
                    .is_some_and(|s| s.to_string_lossy().starts_with("^\\.")))
        {
            vis.hidden = true;
        }
    }

    // add vis flags

    if vis.all() {
        ret.push("--hidden".into());
        ret.push("--no-ignore".into());
    } else {
        if vis.hidden || vis.hidden_only {
            ret.push("--hidden".into());
        }
        if !vis.ignore {
            ret.push("--no-ignore".into());
        }
    }
    // todo: lowpri: maybe we want to pop off other -t args as well
    if vis.dirs {
        ret.push("-t".into());
        ret.push("d".into());
    } else if vis.files {
        ret.push("-t".into());
        ret.push("f".into());
    }

    // add -E
    if !vis.all() {
        let search_paths = &paths[..paths.len().saturating_sub(1)];
        let roots: Vec<PathBuf> = if search_paths.is_empty() {
            vec![cwd.to_path_buf()]
        } else {
            search_paths
                .iter()
                .map(|p| {
                    let p = Path::new(p);
                    if p.is_absolute() {
                        p.to_path_buf()
                    } else {
                        cwd.join(p)
                    }
                })
                .collect()
        };

        let mut seen = BTreeSet::new();
        for e in &cfg.exclusions {
            let is_tilde =
                e == "~" || e.starts_with("~/") || (cfg!(windows) && e.starts_with("~\\"));
            let trailing_slash = e.ends_with('/') || (cfg!(windows) && e.ends_with('\\'));

            if is_tilde {
                let expanded = crate::utils::path::expand_tilde(e);
                let abs_e = Path::new(&expanded);
                for root in &roots {
                    if root.starts_with(abs_e) {
                        continue;
                    }
                    if let Ok(rel) = abs_e.strip_prefix(root) {
                        push_exclusion(
                            &mut ret,
                            &mut seen,
                            format_rooted_glob(rel, trailing_slash),
                        );
                    }
                }
            } else if Path::new(e).is_absolute() {
                let abs_e = Path::new(e);
                for root in &roots {
                    if root.starts_with(abs_e) {
                        continue;
                    }
                    if *root != *Path::new(std::path::MAIN_SEPARATOR_STR)
                        && let Ok(rel) = abs_e.strip_prefix(root)
                    {
                        push_exclusion(
                            &mut ret,
                            &mut seen,
                            format_rooted_glob(rel, trailing_slash),
                        );
                    } else {
                        push_exclusion(&mut ret, &mut seen, e.clone());
                    }
                }
            } else {
                push_exclusion(&mut ret, &mut seen, e.clone());
            }
        }

        // `--hidden` would otherwise descend into VCS metadata, which no ignore
        // file covers. Matches the walker's VCS pruning.
        if vis.ignore {
            for vcs in VCS_DIRS {
                for glob in [format!("**/{vcs}/**"), format!("**/{vcs}")] {
                    ret.push("-E".into());
                    ret.push(glob.into());
                }
            }
        }
    }

    // pattern is the last arg
    if let Some(pattern) = paths.last() {
        ret.push("--and".into());
        ret.push(pattern.clone());
    }

    // add search paths
    for p in &paths[..paths.len().saturating_sub(1)] {
        ret.push("--search-path".into());
        ret.push(p.clone());
    }
    ret.push("--color=never".into());
    // null separator
    ret.push("--print0".into());

    ret.append(&mut extra_args);

    ret
}

/// Whether the last query argument opts into hidden files with a leading `.`.
pub fn last_query_starts_with_dot(paths: &[OsString]) -> bool {
    paths.last().and_then(|s| s.to_str()).is_some_and(|s| {
        let mut chars = s.chars();
        s.len() > 1 && chars.next() == Some('.')
    })
}

/// Resolve [`FileTypeArg::Group`]s into extension args using the custom
/// `[categories]` table of the lessfilter config: each category's mime
/// strings are expanded to the extensions known for them (`image/*` expands
/// to every image extension). Unknown groups and mimes without known
/// extensions are logged and skipped.
pub fn resolve_group_types(
    types: &[FileTypeArg],
    lcfg: &LessfilterConfig,
) -> Vec<FileTypeArg> {
    let mut resolved = Vec::with_capacity(types.len());
    let mut seen_exts = BTreeSet::new();

    for t in types {
        let FileTypeArg::Group(name) = t else {
            resolved.push(t.clone());
            continue;
        };

        let Some(mimes) = lcfg.categories.get(name) else {
            wbog!(
                "-t {name}: no category '{name}' in the [categories] table of the lessfilter config; skipping"
            );
            continue;
        };

        let mut added = 0;
        for mime in mimes {
            let Some(exts) = mime_guess::get_mime_extensions_str(&mime.to_string()) else {
                wbog!("-t {name}: mime '{mime}' has no known extensions; skipping");
                continue;
            };
            for ext in exts {
                if seen_exts.insert((*ext).to_string()) {
                    resolved.push(FileTypeArg::Ext((*ext).to_string()));
                    added += 1;
                }
            }
        }

        if added == 0 {
            wbog!("-t {name}: category resolved to no extensions; skipping");
        }
    }

    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_fd_args_multiple_search_paths() {
        let paths = vec![
            OsString::from("/path/one"),
            OsString::from("/path/two"),
            OsString::from(r"\.git$"),
        ];
        let cfg = FdConfig::default();
        let args = build_fd_args(
            Path::new("/"),
            Visibility::default(),
            &[],
            &paths,
            &[],
            &cfg,
        );

        let search_paths: Vec<_> = args
            .windows(2)
            .filter(|w| w[0] == "--search-path")
            .map(|w| w[1].to_str().unwrap())
            .collect();

        assert_eq!(search_paths, vec!["/path/one", "/path/two"]);
    }

    #[test]
    fn test_build_fd_args_exclusions_tilde() {
        let home = PathBuf::from(crate::utils::path::expand_tilde("~"));
        let cfg = FdConfig {
            exclusions: vec!["~/Library".into(), "target".into()],
            ..Default::default()
        };

        let exclusions_for = |cwd: &Path| -> Vec<String> {
            build_fd_args(cwd, Visibility::default(), &[], &[], &[], &cfg)
                .windows(2)
                .filter(|w| w[0] == "-E")
                .map(|w| w[1].to_string_lossy().into_owned())
                .collect()
        };

        // From ~: root-relative /Library
        let from_home = exclusions_for(&home);
        assert!(from_home.contains(&"/Library".to_string()));
        assert!(from_home.contains(&"target".to_string()));

        // From parent of ~: relative to that parent
        if let Some(parent) = home.parent() {
            let home_name = home.file_name().unwrap().to_string_lossy();
            let from_parent = exclusions_for(parent);
            assert!(from_parent.contains(&format!("/{home_name}/Library")));
        }

        // From inside ~/Library: omitted
        let inside = exclusions_for(&home.join("Library").join("Mail"));
        assert!(!inside.iter().any(|e| e.contains("Library")));
        assert!(inside.contains(&"target".to_string()));
    }
}
