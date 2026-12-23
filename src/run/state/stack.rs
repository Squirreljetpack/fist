#![allow(clippy::upper_case_acronyms)]
#![allow(unused_variables)]

use std::{
    cell::RefCell,
    mem::discriminant,
    path::{Path, PathBuf},
    sync::Arc,
};

use log::{self};
use matchmaker::SSS;

use fist_types::filters::Visibility;

use crate::{
    abspath::AbsPath,
    aliases::RenderCtx,
    cli::paths::__home,
    run::{
        FsInjector, FsView,
        state::{GLOBAL, InitialNoRelative, STORE, TOAST},
    },
    watcher::{WatchOptions, WatcherMessage},
};

thread_local! {
    static STACK: RefCell<STACK> = const { RefCell::new(STACK::new()) }
}

pub struct STACK {
    stack: Vec<FsView>, // invariants: nonempty
    index: usize,
}
impl STACK {
    const fn new() -> Self {
        Self {
            stack: Vec::new(),
            index: 0,
        }
    }

    pub fn init(view: FsView) {
        super::policy::reset_for_new_stack();
        STACK.with(|s| {
            *s.borrow_mut() = Self {
                stack: vec![view],
                index: 0,
            }
        });
    }

    pub fn len() -> usize {
        STACK.with(|s| s.borrow().stack.len())
    }

    pub fn push(view: FsView) -> bool {
        let same = STACK.with(|cell| {
            let Self { stack, index } = &mut *cell.borrow_mut();
            stack.truncate(*index + 1);

            let same = discriminant(&stack[*index]) == discriminant(&view);

            *index += 1;

            log::debug!("Pushed: {view:?}");
            stack.push(view);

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

    /// returns true if newly entering history view
    pub fn swap_history() -> bool {
        let Some((ret, folders)) = STACK.with(|cell| {
            let Self { stack, index, .. } = &mut *cell.borrow_mut();
            let c = &stack[*index];
            // If we are in history, and we were in the other history, switch back to it
            if *index > 0
                && matches!(
                    stack[*index - 1],
                    FsView::Files { .. } | FsView::Folders { .. }
                )
                && matches!(c, FsView::Files { .. } | FsView::Folders { .. })
                && &stack[*index - 1] != c
            {
                *index -= 1;
                return None;
            }

            // otherwise, create a new view: folders unless we are already in it.
            Some((
                !matches!(stack[*index], FsView::Folders { .. } | FsView::Files { .. }),
                !matches!(stack[*index], FsView::Folders { .. }),
            ))
        }) else {
            // toggled between the two history views in place
            TOAST::clear();
            return false;
        };

        // sort before pushing so `set_initial_sort` sees the view we are leaving
        // as the previous view
        let view = FsView::new_history(folders).set_initial_sort();

        STACK.with(|cell| {
            let Self { stack, index, .. } = &mut *cell.borrow_mut();
            stack.truncate(*index + 1);
            *index += 1;

            log::debug!("Pushed: {view:?}");
            stack.push(view);
        });

        TOAST::clear();
        ret
    }

    pub fn with_current_mut<R, F: FnOnce(&mut FsView) -> R>(f: F) -> R {
        STACK.with(|cell| {
            let Self { stack, index, .. } = &mut *cell.borrow_mut();
            f(&mut stack[*index])
        })
    }

    pub fn with_current<R, F: FnOnce(&FsView) -> R>(f: F) -> R {
        STACK.with(|cell| {
            let Self { stack, index, .. } = &*cell.borrow();
            f(&stack[*index])
        })
    }

    /// Returns whether it pushed (view type is different)
    pub fn set_or_push(view: FsView) -> bool {
        let different_type = Self::with_current(|current| current != &view);

        if !different_type {
            // update current in place
            Self::with_current_mut(|p| *p = view);
            TOAST::clear();
        } else {
            STACK::push(view);
        }

        different_type
    }

    // pub fn with_previous<R, F>(f: F) -> Option<R>
    // where
    // F: FnOnce(&FsView, bool) -> R,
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
        let cfg = GLOBAL::cfg().clone();
        Self::with_current(|view| {
            let msg = match view {
                FsView::Nav { cwd, vis, .. } => WatcherMessage::Switch(
                    cwd.inner(),
                    WatchOptions {
                        hidden: vis.hidden(),
                        ignore: vis.ignore(),
                        ..Default::default()
                    },
                ),
                FsView::Custom {
                    cwd,
                    cmd: Some(_),
                    watch: true,
                    vis,
                    ..
                } => WatcherMessage::Switch(
                    cwd.inner(),
                    WatchOptions {
                        hidden: vis.hidden(),
                        ignore: false,
                        recursive: true,
                    },
                ),
                FsView::Custom { .. } | FsView::Find { .. } | FsView::Search { .. } => {
                    // Callback reloads on small sizes; piped custom input is never watched
                    WatcherMessage::Pause
                }
                _ => WatcherMessage::Pause,
            };
            GLOBAL::send_watcher(msg);
            view.populate(injector, &cfg, callback);
        });
    }
}

// ---------------- utilities
impl STACK {
    /// The column context for the next populate: the initial cd-mode view has
    /// no parent to be relative to, so it renders absolute paths; every other
    /// view renders relative to its cwd.
    pub fn render_ctx() -> RenderCtx {
        let no_relative = STACK.with(|cell| {
            let Self { index, .. } = &*cell.borrow();
            *index == 0 && STORE::contains::<InitialNoRelative>()
        });
        RenderCtx::new(if no_relative {
            None
        } else {
            Self::cwd().map(Arc::new)
        })
    }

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
                    FsView::Files { .. } | FsView::Folders { .. } | FsView::Stash { .. } => {
                        seen = true
                    }
                    FsView::Nav { cwd, .. }
                    | FsView::Custom { cwd, .. }
                    | FsView::Find { cwd, .. }
                    | FsView::Search { cwd, .. } => {
                        return Some(cwd.clone());
                    }
                    FsView::Programs { .. } => return None,
                    FsView::Mounts { .. } => return None,
                }
            }

            // FsView::Files looks for the last directory, or else the original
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
            if let FsView::Nav { cwd, .. } = &stack[*index] {
                Some(cwd.clone())
            } else {
                None
            }
        })
    }

    /// Returns the visibility of the current view, or the most recent
    /// ancestor view that stores visibility. Defaults to [`Visibility::DEFAULT`].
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

    pub fn has_prev() -> bool {
        STACK.with(|cell| cell.borrow().index > 0)
    }

    pub fn has_next() -> bool {
        !Self::is_last()
    }

    pub fn is_last() -> bool {
        STACK.with(|cell| {
            let Self { stack, index, .. } = &*cell.borrow();
            *index == stack.len() - 1
        })
    }

    /// Drop every view listing a directory inside `prefix`, so views do not
    /// outlive a volume that is about to be unmounted. The view the user is on
    /// is kept while it survives; when every view is inside `prefix` the
    /// current view is replaced by one for the home directory (or the root,
    /// when home is on the volume too), so the stack never ends up empty.
    /// Returns whether the current view changed and must be reloaded
    /// (`fs_reload(state, true, true)`).
    pub fn remove_within(prefix: &Path) -> bool {
        let (all_inside, current_removed) = STACK.with(|cell| {
            let Self { stack, index } = &mut *cell.borrow_mut();
            let current = *index;

            let mut drop = Vec::new();
            for (i, view) in stack.iter().enumerate() {
                if view.cwd().is_some_and(|cwd| cwd.starts_with(prefix)) {
                    drop.push(i);
                }
            }
            let all_inside = drop.len() == stack.len();
            // the stack is never empty: the current view stays as the
            // placeholder replaced below
            if all_inside {
                drop.retain(|&i| i != current);
            }

            let mut kept = Vec::with_capacity(stack.len() - drop.len());
            let mut new_index = 0;
            for (i, view) in stack.drain(..).enumerate() {
                if drop.contains(&i) {
                    log::debug!("Dropped view at {i} (inside {})", prefix.display());
                    continue;
                }
                if i <= current {
                    new_index = kept.len();
                }
                kept.push(view);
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

            let view = FsView::new_nav(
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
                stack[*index] = view;
            });
        }

        all_inside || current_removed
    }

    // don't save index for rg and find because order is not guaranteed
    /// Save input and cursor for `view`; search views are handled by
    /// [`crate::run::reload::fs_reload`].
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
                FsView::Custom { input, .. }
                | FsView::Nav { input, .. }
                | FsView::Files { input, .. }
                | FsView::Folders { input, .. }
                | FsView::Stash { input, .. }
                | FsView::Mounts { input, .. } => {
                    log::debug!("saving: {content} {cursor}");
                    *input = (content, cursor)
                }
                FsView::Find { input, .. } => {
                    // input.0 = content,
                    *input = (content, cursor)
                }
                _ => {}
            }
        });
    }

    // only restore index of nav and custom views (is this what we want?)
    // see also [FsView::get_input]
    pub fn take_maybe_index() -> Option<u32> {
        let i = STACK.with(|cell| {
            let Self { stack, index, .. } = &mut *cell.borrow_mut();
            match &mut stack[*index] {
                FsView::Custom { input, .. }
                | FsView::Find { input, .. }
                | FsView::Search { input, .. }
                | FsView::Nav { input, .. }
                | FsView::Files { input, .. }
                | FsView::Folders { input, .. }
                | FsView::Stash { input, .. }
                | FsView::Mounts { input, .. } => {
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

    pub fn in_programs() -> bool {
        STACK::with_current(|x| matches!(x, FsView::Programs { .. }))
    }
    pub fn in_rg() -> bool {
        STACK::with_current(|x| matches!(x, FsView::Search { .. }))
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

        STACK::init(FsView::Nav {
            cwd: p1.clone(),
            sort: Default::default(),
            vis: Default::default(),
            depth: 1,
            input: (String::new(), 0),
            complete: Default::default(),
        });

        assert_eq!(STACK::cwd(), Some(p1.clone()));

        // Push new view
        STACK::push(FsView::Nav {
            cwd: p2.clone(),
            sort: Default::default(),
            vis: Default::default(),
            depth: 1,
            input: (String::new(), 0),
            complete: Default::default(),
        });

        assert_eq!(STACK::cwd(), Some(p2.clone()));

        // the thread-local stack is main-thread only: `STACK::cwd()` on a
        // background thread sees an empty stack (the render cwd is snapshotted
        // main-thread-side by STACK::render_ctx)
        let bg_cwd = std::thread::spawn(STACK::cwd).join().unwrap();
        assert_eq!(bg_cwd, None);
    }

    #[test]
    fn test_stack_visibility() {
        GLOBAL::init_test_senders();
        let p1 = AbsPath::new_unchecked(Path::new("/tmp/test_dir1"));
        let mut vis1 = Visibility::DEFAULT;
        vis1.hidden = true;

        STACK::init(FsView::Nav {
            cwd: p1.clone(),
            sort: Default::default(),
            vis: vis1,
            depth: 1,
            input: (String::new(), 0),
            complete: Default::default(),
        });

        assert_eq!(STACK::visibility(), vis1);

        // Push a non-vis view (Programs)
        STACK::push(FsView::Programs {
            sort: Default::default(),
            pending: Vec::new(),
        });

        // Should look backward and find vis1
        assert_eq!(STACK::visibility(), vis1);

        // Push a new Nav view with different vis
        let p2 = AbsPath::new_unchecked(Path::new("/tmp/test_dir2"));
        let mut vis2 = Visibility::DEFAULT;
        vis2.files = true;

        STACK::push(FsView::Nav {
            cwd: p2.clone(),
            sort: Default::default(),
            vis: vis2,
            depth: 1,
            input: (String::new(), 0),
            complete: Default::default(),
        });

        assert_eq!(STACK::visibility(), vis2);

        // Back to Programs view
        assert!(STACK::stack_prev());
        // Programs view should look back and see vis1
        assert_eq!(STACK::visibility(), vis1);
    }

    fn nav(dir: &str) -> FsView {
        FsView::new_nav(
            AbsPath::new_unchecked(Path::new(dir)),
            Visibility::DEFAULT,
            Default::default(),
        )
    }

    #[test]
    fn remove_within_drops_views_inside_a_volume() {
        GLOBAL::init_test_senders();
        let volume = Path::new("/volumes/foo");
        let outside = AbsPath::new_unchecked(Path::new("/tmp"));

        STACK::init(nav("/home"));
        STACK::push(nav("/volumes/foo"));
        STACK::push(nav("/volumes/foo/sub"));
        STACK::push(nav("/tmp"));

        // views inside are dropped, the current view and its position stay
        assert!(!STACK::remove_within(volume));
        assert_eq!(STACK::len(), 2);
        assert_eq!(STACK::nav_cwd(), Some(outside.clone()));
        assert!(STACK::is_last());

        // a current view inside is dropped too: the nearest view below it takes over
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
