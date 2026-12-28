use cba::{
    bath::{PathExt, find_root},
    birs,
    bog::{BogOkExt, BogUnwrapExt, wbog},
    ebog, expr_as_path_fn,
};

use std::{
    env,
    ffi::OsString,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

pub const BINARY_FULL: &str = "fist";
pub const BINARY_SHORT: &str = "fs";
pub const FS_TMP_DIR_ENV: &str = "FS_TMP_DIR";

// ---------------------- DIRS ----------------------
expr_as_path_fn!(
    cache_dir,
    birs::cache_dir(BINARY_FULL)._ebog("Failed to determine cache directory")
);

expr_as_path_fn!(
    state_dir,
    birs::state_dir(BINARY_FULL)._ebog("Failed to determine state directory")
);

expr_as_path_fn!(
    config_dir,
    birs::config_dir(BINARY_FULL).unwrap_or_default()
);

/// The per-session temp parent (`<tmp>/fist/<pid>-<nanos>`), created on first use.
/// Adopts `FS_TMP_DIR` when inherited from a parent `fs` session so preview
/// subprocesses share the session cache and exit cleanup.
pub fn tmp_dir() -> Result<PathBuf, String> {
    let path = env::var_os(FS_TMP_DIR_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| env::temp_dir().join(BINARY_FULL).join(process_unique_id()));
    std::fs::create_dir_all(&path)
        .map(|_| path.clone())
        .map_err(|_| format!("failed to create {}", path.display()))
}

/// Identifies this process's temp subdir: pid plus the start time in
/// nanoseconds, so concurrent runs never share a dir.
fn process_unique_id() -> String {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    format!("{pid}-{nanos}")
}
// --------------------------------

pub fn current_exe() -> std::ffi::OsString {
    std::env::current_exe()
        .map(OsString::from)
        .unwrap_or(BINARY_SHORT.into())
}

// preserve shell path representation
fn cwd() -> PathBuf {
    let pwd_path = env::var("PWD").map(PathBuf::from).ok();

    let resolved = match env::current_dir() {
        Ok(current) => {
            if let Some(pwd) = &pwd_path {
                if let (Ok(pwd_canon), Ok(current_canon)) =
                    (pwd.canonicalize(), current.canonicalize())
                {
                    if pwd_canon == current_canon {
                        return pwd.simplify().into_owned();
                    }
                }
            }
            current
        }
        Err(e) => {
            // fallback: walk up PWD until valid
            if let Some(mut path) = pwd_path {
                while !path.exists() {
                    if !path.pop() {
                        break;
                    }
                }
                wbog!(
                    "current_dir() failed, starting in closest existing parent: {}",
                    path.display()
                );
                path
            } else {
                ebog!("{e}");
                std::process::exit(1);
            }
        }
    };
    resolved.simplify().into_owned()
}

// the absolute current directory AT INITIALIZATION
expr_as_path_fn!(__cwd, cwd());

// the absolute home directory, or root
expr_as_path_fn!(
    __home,
    birs::home_dir().unwrap_or(find_root().unwrap_or(PathBuf::from(std::path::MAIN_SEPARATOR_STR)))
);

// the per-process temp parent (`<tmp>/fist/<pid>-<nanos>`), created on first use
expr_as_path_fn!(__tmp, tmp_dir().__ebog());

// the archive extraction root: `<tmp>/fist/<pid>-<nanos>/unzip`
expr_as_path_fn!(__unzip, __tmp().join("unzip"));

// the session thumbnail cache: `<tmp>/fist/<pid>-<nanos>/thumbnails`
expr_as_path_fn!(__thumbnails, __tmp().join("thumbnails"));

// ---------------------- FILES ----------------------
#[cfg(debug_assertions)]
expr_as_path_fn!(mm_cfg_path, config_dir().join("mm.dev.toml"));
#[cfg(not(debug_assertions))]
expr_as_path_fn!(mm_cfg_path, config_dir().join("mm.toml"));

#[cfg(debug_assertions)]
expr_as_path_fn!(pager_cfg_path, config_dir().join("pager.dev.toml"));
#[cfg(not(debug_assertions))]
expr_as_path_fn!(pager_cfg_path, config_dir().join("pager.toml"));

#[cfg(debug_assertions)]
expr_as_path_fn!(config_path, config_dir().join("dev.toml"));
#[cfg(not(debug_assertions))]
expr_as_path_fn!(config_path, config_dir().join("config.toml"));

#[cfg(debug_assertions)]
expr_as_path_fn!(
    lessfilter_cfg_path,
    config_dir().join("lessfilter.dev.toml")
);
#[cfg(not(debug_assertions))]
expr_as_path_fn!(lessfilter_cfg_path, config_dir().join("lessfilter.toml"));

// menu actions: the primary file plus the actions folder merged in
// sorted-filename order (see [`MenuActions::load_all`])
#[cfg(debug_assertions)]
expr_as_path_fn!(actions_path, config_dir().join("actions.dev.toml"));
#[cfg(not(debug_assertions))]
expr_as_path_fn!(actions_path, config_dir().join("actions.toml"));

expr_as_path_fn!(actions_dir, config_dir().join("actions"));

#[cfg(debug_assertions)]
expr_as_path_fn!(mounts_path, config_dir().join("mounts.dev.toml"));
#[cfg(not(debug_assertions))]
expr_as_path_fn!(mounts_path, config_dir().join("mounts.toml"));
