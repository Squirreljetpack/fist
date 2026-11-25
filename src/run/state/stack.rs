#![allow(clippy::upper_case_acronyms)]
#![allow(unused_variables)]

use std::{
    cell::RefCell,
    mem::discriminant,
    path::{Path, PathBuf},
    sync::RwLock,
};

use log::{self};
use matchmaker::SSS;

use fist_types::filters::Visibility;

use crate::{
    abspath::AbsPath,
    cli::paths::__home,
    run::{
        FsInjector, FsPane,
        state::{GLOBAL, InitialNoRelative, STORE, TOAST},
    },
    watcher::{WatchOptions, WatcherMessage},
};

thread_local! {
    static STACK: RefCell<STACK> = const { RefCell::new(STACK::new()) }
}

/// The cwd used by [`crate::run::item::PathItem::render`] for relative-path
/// display. Set once per populate ([`STACK::populate`]); `None` disables
/// relative display (initial pane, or no cwd).
///
/// Replaces the per-render `STACK::cwd()` lookup: render runs on background
/// threads (injector/worker) that do not share the main thread's `STACK`
/// thread-local, so the value is snapshotted here on the main thread instead.
static RENDER_PATH: RwLock<Option<AbsPath>> = RwLock::new(None);

/// Set the render cwd for the ongoing populate. `None` disables relative
/// path display (see [`render_path`]).
pub fn set_render_path(path: Option<AbsPath>) {
    if let Ok(mut lock) = RENDER_PATH.write() {
        *lock = path;
    }
}

/// The render cwd for the ongoing populate, or `None` (no relative display).
pub fn render_path() -> Option<AbsPath> {
    RENDER_PATH.read().ok().and_then(|g| g.clone())
}

pub struct STACK {
    stack: Vec<FsPane>, // invariants: nonempty
    index: usize,
}
impl STACK {
    const fn new() -> Self {
        Self {
            stack: Vec::new(),
            index: 0,
        }
    }

    pub fn init(pane: FsPane) {
        STACK.with(|s| {
            *s.borrow_mut() = Self {
                stack: vec![pane],
                index: 0,
            }
        });
    }

    pub fn len() -> usize {
        STACK.with(|s| s.borrow().stack.len())
    }

    pub fn push(pane: FsPane) -> bool {
        let same = STACK.with(|cell| {
            let Self { stack, index } = &mut *cell.borrow_mut();
            stack.truncate(*index + 1);

            let same = discriminant(&stack[*index]) == discriminant(&pane);

            *index += 1;

            log::debug!("Pushed: {pane:?}");
            stack.push(pane);

            same
        });
        TOAST::clear();
        same
    }

    pub fn stack_prev() -> bool {
        let moved = STACK.with(|cell| {
            let Self { stack, index, .. } = &mut *cell.borrow_mut();
            if *index > 0 {
                *index -= 1;
                true
            } else {
                false
            }
        });
        if moved {
            TOAST::clear();
        }
        moved
    }

    pub fn stack_next() -> bool {
        let moved = STACK.with(|cell| {
            let Self { stack, index, .. } = &mut *cell.borrow_mut();
            if *index < stack.len() - 1 {
                *index += 1;
                true
            } else {
                false
            }
        });
        if moved {
            TOAST::clear();
        }
        moved
    }

    /// returns true if newly entering history pane
    pub fn swap_history() -> bool {
        let Some((ret, folders)) = STACK.with(|cell| {
            let Self { stack, index, .. } = &mut *cell.borrow_mut();
            let c = &stack[*index];
            // If we are in history, and we were in the other history, switch back to it
            if *index > 0
                && matches!(
                    stack[*index - 1],
                    FsPane::Files { .. } | FsPane::Folders { .. }
                )
                && matches!(c, FsPane::Files { .. } | FsPane::Folders { .. })
                && &stack[*index - 1] != c
            {
                *index -= 1;
                return None;
            }

            // otherwise, create a new pane: folders unless we are already in it.
            Some((
                !matches!(stack[*index], FsPane::Folders { .. } | FsPane::Files { .. }),
                !matches!(stack[*index], FsPane::Folders { .. }),
            ))
        }) else {
            // toggled between the two history panes in place
            TOAST::clear();
            return false;
        };

        // sort before pushing so `set_initial_sort` sees the pane we are leaving
        // as the previous pane
        let pane = FsPane::new_history(folders).set_initial_sort();

        STACK.with(|cell| {
            let Self { stack, index, .. } = &mut *cell.borrow_mut();
            stack.truncate(*index + 1);
            *index += 1;

            log::debug!("Pushed: {pane:?}");
            stack.push(pane);
        });

        TOAST::clear();
        ret
    }

    pub fn with_current_mut<R, F: FnOnce(&mut FsPane) -> R>(f: F) -> R {
        STACK.with(|cell| {
            let Self { stack, index, .. } = &mut *cell.borrow_mut();
            f(&mut stack[*index])
        })
    }

    pub fn with_current<R, F: FnOnce(&FsPane) -> R>(f: F) -> R {
        STACK.with(|cell| {
            let Self { stack, index, .. } = &*cell.borrow();
            f(&stack[*index])
        })
    }

    /// Returns whether it pushed (pane type is different)
    pub fn set_or_push(pane: FsPane) -> bool {
        let different_type = Self::with_current(|current| current != &pane);

        if !different_type {
            // update current in place
            Self::with_current_mut(|p| *p = pane);
            TOAST::clear();
        } else {
            STACK::push(pane);
        }

        different_type
    }

    // pub fn with_previous<R, F>(f: F) -> Option<R>
    // where
    // F: FnOnce(&FsPane, bool) -> R,
    // {
    //     STACK.with(|cell| {
    //         let borrowed = cell.borrow();
    //         let Self { stack, index, .. } = &*borrowed;

    //         if *index > 0 {
    //             let current = &stack[*index];
    //             let prev = &stack[*index - 1];
    //             let same_variant = discriminant(prev) == discriminant(current);

    //             Some(f(prev, same_variant))
    //         } else {
    //             None
    //         }
    //     })
    // }

    pub fn populate(
        injector: FsInjector,
        callback: impl FnOnce() + SSS,
    ) {
        // the render cwd for this populate: the initial pane (index 0) with
        // the InitialNoRelative marker renders without one — path.relative
        // never triggers — otherwise the stack cwd
        let no_relative = STACK.with(|cell| {
            let Self { stack, index, .. } = &*cell.borrow();
            *index == 0 && STORE::contains::<InitialNoRelative>()
        });
        set_render_path(if no_relative { None } else { Self::cwd() });

        let cfg = GLOBAL::cfg().clone();
        Self::with_current(|pane| {
            let msg = match pane {
                FsPane::Nav { cwd, vis, .. } | FsPane::Custom { cwd, vis, .. } => {
                    WatcherMessage::Switch(
                        cwd.inner(),
                        WatchOptions {
                            hidden: vis.hidden(),
                            ignore: vis.ignore(),
                            ..Default::default()
                        },
                    )
                }
                FsPane::Find { .. } | FsPane::Search { .. } => {
                    // Callback reloads on small sizes
                    WatcherMessage::Pause
                }
                _ => WatcherMessage::Pause,
            };
            GLOBAL::send_watcher(msg);
            pane.populate(injector, &cfg, callback);
        });
    }
}

// ---------------- utilities
impl STACK {
    /// Return the cwd for Nav/Custom/Fd/Rg
    pub fn cwd() -> Option<AbsPath> {
        STACK.with(|cell| {
            let Self { stack, index, .. } = &*cell.borrow();
            if stack.is_empty() {
                return None;
            }
            let mut seen = false;
            for s in stack[0..=*index].iter().rev() {
                match s {
                    FsPane::Files { .. } | FsPane::Folders { .. } | FsPane::Stash { .. } => {
                        seen = true
                    }
                    FsPane::Nav { cwd, .. }
                    | FsPane::Custom { cwd, .. }
                    | FsPane::Find { cwd, .. }
                    | FsPane::Search { cwd, .. } => {
                        return Some(cwd.clone());
                    }
                    FsPane::Apps { .. } => return None,
                    FsPane::Mounts { .. } => return None,
                }
            }

            // FsPane::Files looks for the last directory, or else the original
            seen.then_some(AbsPath::initial())
        })
    }

    /// Corresponds to the cwd displayed in prompt.
    pub fn _cwd() -> AbsPath {
        STACK::cwd().unwrap_or(AbsPath::initial())
    }
    pub fn nav_cwd() -> Option<AbsPath> {
        STACK.with(|cell| {
            let Self { stack, index, .. } = &*cell.borrow();
            if let FsPane::Nav { cwd, .. } = &stack[*index] {
                Some(cwd.clone())
            } else {
                None
            }
        })
    }

    /// Returns the visibility of the current pane, or the most recent
    /// ancestor pane that stores visibility. Defaults to [`Visibility::DEFAULT`].
    pub fn visibility() -> Visibility {
        STACK.with(|cell| {
            let Self { stack, index, .. } = &*cell.borrow();
            if stack.is_empty() {
                return Visibility::DEFAULT;
            }
            for s in stack[0..=*index].iter().rev() {
                if let Some(vis) = s.vis() {
                    return vis;
                }
            }
            Visibility::DEFAULT
        })
    }

    pub fn is_last() -> bool {
        STACK.with(|cell| {
            let Self { stack, index, .. } = &*cell.borrow();
            *index == stack.len() - 1
        })
    }

    /// Drop every pane listing a directory inside `prefix`, so panes do not
    /// outlive a volume that is about to be unmounted. The pane the user is on
    /// is kept while it survives; when every pane is inside `prefix` the
    /// current pane is replaced by one for the home directory (or the root,
    /// when home is on the volume too), so the stack never ends up empty.
    /// Returns whether the current pane changed and must be reloaded
    /// (`fs_reload(state, true, true)`).
    pub fn remove_within(prefix: &Path) -> bool {
        let (all_inside, current_removed) = STACK.with(|cell| {
            let Self { stack, index } = &mut *cell.borrow_mut();
            let current = *index;

            let mut drop = Vec::new();
            for (i, pane) in stack.iter().enumerate() {
                if pane.cwd().is_some_and(|cwd| cwd.starts_with(prefix)) {
                    drop.push(i);
                }
            }
            let all_inside = drop.len() == stack.len();
            // the stack is never empty: the current pane stays as the
            // placeholder replaced below
            if all_inside {
                drop.retain(|&i| i != current);
            }

            let mut kept = Vec::with_capacity(stack.len() - drop.len());
            let mut new_index = 0;
            for (i, pane) in stack.drain(..).enumerate() {
                if drop.contains(&i) {
                    log::debug!("Dropped pane at {i} (inside {})", prefix.display());
                    continue;
                }
                if i <= current {
                    new_index = kept.len();
                }
                kept.push(pane);
            }

            let current_removed = drop.contains(&current);
            *stack = kept;
            *index = new_index;
            (all_inside, current_removed)
        });

        if all_inside {
            // the placeholder lists the volume itself: move it somewhere that
            // survives the unmount rather than leave a dead history entry
            let home = __home();
            let fallback = if home.starts_with(prefix) {
                // home is on the volume too
                PathBuf::from(std::path::MAIN_SEPARATOR_STR)
            } else {
                home.to_path_buf()
            };

            let pane = FsPane::new_nav(
                AbsPath::new_unchecked(fallback),
                Self::visibility(),
                Default::default(),
            )
            .set_initial_sort();

            STACK.with(|cell| {
                let Self { stack, index, .. } = &mut *cell.borrow_mut();
                log::debug!(
                    "Replaced placeholder at {index} (inside {})",
                    prefix.display()
                );
                stack[*index] = pane;
            });
        }

        all_inside || current_removed
    }

    // don't save index for rg and find because order is not guaranteed
    /// Note that because state is saved on update (and initialization) for [`FsPane::Search`] (see [`crate::run::reload::fs_reload`]), rg is omitted here
    // todo: lowpri: configurable save
    pub fn save_input(
        content: String,
        cursor: u32,
    ) {
        // `ResultsUI::index()` returns `u32::MAX` when the cursor is disabled;
        // don't persist it as a real list position to jump to on reload.
        let cursor = if cursor == u32::MAX { 0 } else { cursor };
        STACK.with(|cell| {
            let Self { stack, index, .. } = &mut *cell.borrow_mut();
            match &mut stack[*index] {
                FsPane::Custom { input, .. }
                | FsPane::Nav { input, .. }
                | FsPane::Files { input, .. }
                | FsPane::Folders { input, .. }
                | FsPane::Stash { input, .. }
                | FsPane::Mounts { input, .. } => {
                    log::debug!("saving: {content} {cursor}");
                    *input = (content, cursor)
                }
                FsPane::Find { input, .. } => {
                    // input.0 = content,
                    *input = (content, cursor)
                }
                _ => {}
            }
        });
    }

    // only restore index of nav and custom panes (is this what we want?)
    // see also [FsPane::get_input]
    pub fn take_maybe_index() -> Option<u32> {
        let i = STACK.with(|cell| {
            let Self { stack, index, .. } = &mut *cell.borrow_mut();
            match &mut stack[*index] {
                FsPane::Custom { input, .. }
                | FsPane::Find { input, .. }
                | FsPane::Search { input, .. }
                | FsPane::Nav { input, .. }
                | FsPane::Files { input, .. }
                | FsPane::Folders { input, .. }
                | FsPane::Stash { input, .. }
                | FsPane::Mounts { input, .. } => {
                    let ret = std::mem::take(&mut input.1);
                    // 0 -> None because we only store index
                    (ret != 0).then_some(ret)
                }
                _ => None,
            }
        });

        log::trace!("Took stashed index {i:?}");

        i
    }

    pub fn in_app() -> bool {
        STACK::with_current(|x| matches!(x, FsPane::Apps { .. }))
    }
    pub fn in_rg() -> bool {
        STACK::with_current(|x| matches!(x, FsPane::Search { .. }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn test_cwd() {
        GLOBAL::init_test_senders();
        let p1 = AbsPath::new_unchecked(Path::new("/tmp/test_dir1"));
        let p2 = AbsPath::new_unchecked(Path::new("/tmp/test_dir2"));

        STACK::init(FsPane::Nav {
            cwd: p1.clone(),
            sort: Default::default(),
            vis: Default::default(),
            depth: 1,
            input: (String::new(), 0),
            complete: Default::default(),
        });

        assert_eq!(STACK::cwd(), Some(p1.clone()));

        // Push new pane
        STACK::push(FsPane::Nav {
            cwd: p2.clone(),
            sort: Default::default(),
            vis: Default::default(),
            depth: 1,
            input: (String::new(), 0),
            complete: Default::default(),
        });

        assert_eq!(STACK::cwd(), Some(p2.clone()));

        // the thread-local stack is main-thread only: `STACK::cwd()` on a
        // background thread sees an empty stack (the ACTIVE_CWD sync was
        // replaced by RENDER_PATH — see set_render_path/populate)
        let bg_cwd = std::thread::spawn(STACK::cwd).join().unwrap();
        assert_eq!(bg_cwd, None);
    }

    #[test]
    fn test_stack_visibility() {
        GLOBAL::init_test_senders();
        let p1 = AbsPath::new_unchecked(Path::new("/tmp/test_dir1"));
        let mut vis1 = Visibility::DEFAULT;
        vis1.hidden = true;

        STACK::init(FsPane::Nav {
            cwd: p1.clone(),
            sort: Default::default(),
            vis: vis1,
            depth: 1,
            input: (String::new(), 0),
            complete: Default::default(),
        });

        assert_eq!(STACK::visibility(), vis1);

        // Push a non-vis pane (Apps)
        STACK::push(FsPane::Apps {
            sort: Default::default(),
            pending: Vec::new(),
        });

        // Should look backward and find vis1
        assert_eq!(STACK::visibility(), vis1);

        // Push a new Nav pane with different vis
        let p2 = AbsPath::new_unchecked(Path::new("/tmp/test_dir2"));
        let mut vis2 = Visibility::DEFAULT;
        vis2.files = true;

        STACK::push(FsPane::Nav {
            cwd: p2.clone(),
            sort: Default::default(),
            vis: vis2,
            depth: 1,
            input: (String::new(), 0),
            complete: Default::default(),
        });

        assert_eq!(STACK::visibility(), vis2);

        // Back to Apps pane
        assert!(STACK::stack_prev());
        // Apps pane should look back and see vis1
        assert_eq!(STACK::visibility(), vis1);
    }

    fn nav(dir: &str) -> FsPane {
        FsPane::new_nav(
            AbsPath::new_unchecked(Path::new(dir)),
            Visibility::DEFAULT,
            Default::default(),
        )
    }

    #[test]
    fn remove_within_drops_panes_inside_a_volume() {
        GLOBAL::init_test_senders();
        let volume = Path::new("/volumes/foo");
        let outside = AbsPath::new_unchecked(Path::new("/tmp"));

        STACK::init(nav("/home"));
        STACK::push(nav("/volumes/foo"));
        STACK::push(nav("/volumes/foo/sub"));
        STACK::push(nav("/tmp"));

        // panes inside are dropped, the current pane and its position stay
        assert!(!STACK::remove_within(volume));
        assert_eq!(STACK::len(), 2);
        assert_eq!(STACK::nav_cwd(), Some(outside.clone()));
        assert!(STACK::is_last());

        // a current pane inside is dropped too: the nearest pane below it takes over
        STACK::push(nav("/volumes/foo/other"));
        assert!(STACK::remove_within(volume));
        assert_eq!(STACK::len(), 2);
        assert_eq!(STACK::nav_cwd(), Some(outside));

        // the whole stack inside: the placeholder is moved out of the volume
        STACK::init(nav("/volumes/foo"));
        STACK::push(nav("/volumes/foo/sub"));
        assert!(STACK::remove_within(volume));
        assert_eq!(STACK::len(), 1);
        assert!(!STACK::nav_cwd().unwrap().starts_with(volume));
    }
}
