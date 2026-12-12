//! The disk-image strategy: attach an image through the platform backend.
//!
//! A filesystem appears at its mount point all at once, never entry by entry,
//! so there is nothing to navigate into until the attach has finished. The
//! mount point is the backend's choice (macOS: `/Volumes/<volume name>`,
//! Linux: `/run/media/<user>/<label>`, each resolving name collisions), so it
//! is known only once the backend has mounted or reported an existing mount.
//!
//! In-flight attaches are [`flight`]'s business: the submit begins a pending
//! row, and the attach task completes or fails it.

use std::path::Path;

use ratatui::text::Span;

use crate::{
    abspath::AbsPath,
    run::{
        action::FsAction,
        item::short_display,
        state::{GLOBAL, TASKS, TOAST, ToastStyle},
    },
};

use super::{MountError, MountRegistry, MountRow, backend, flight, sys};

/// Whether `path` is an image file mountable on this platform.
pub fn supported(path: &Path) -> bool {
    backend::supported(path)
}

/// Make the image at `source` navigable: adopt an existing external attach,
/// or start one and let its completion register the mount points.
pub fn mount(source: &AbsPath) -> Result<Option<AbsPath>, MountError> {
    let source = super::source_key(source.as_path());

    // already attached by someone else (Finder, another fist, an earlier run):
    // adopt that mount instead of attaching a second copy of the same image,
    // and show it in the picker without claiming it for shutdown
    if let Some(points) = backend::attached_at(&source) {
        log::debug!("Reusing existing mount of {}", source.display());
        sys::invalidate_mount_table();
        let table = sys::cached_mount_table();
        for point in &points {
            let fs_type = table.fstype_of(point).unwrap_or_default();
            MountRegistry::register(
                MountRow::adopted(source.clone(), point.clone()).with_fs_type(fs_type),
            );
        }
        if points.len() > 1 {
            // several volumes: the picker is the only way to choose among them
            GLOBAL::send_action(FsAction::ShowMounts);
            return Ok(None);
        }
        return Ok(points.into_iter().next().map(AbsPath::new_unchecked));
    }

    submit(&source)?;
    Ok(None)
}

/// Retry the attach of `source` without navigating: the mounts view's refresh
/// shows the outcome.
pub fn remount(source: &Path) -> Result<(), MountError> {
    let source = super::source_key(source);
    TOAST::notice(
        ToastStyle::Info,
        format!("Remounting: {}", short_display(&source, None).content),
    );
    submit(&source)
}

/// Mount the external volume `device` on the blocking pool, reporting the
/// mount points the backend found.
pub fn mount_external_async(
    device: &Path,
    name: &str,
) -> Result<(), MountError> {
    if flight::begin_external(device, name).is_none() {
        return Ok(());
    }

    // the label the list shows, so the toasts name the drive rather than a node
    let shown = if name.is_empty() {
        short_display(device, None)
    } else {
        Span::raw(name.to_string())
    };
    TOAST::notice(ToastStyle::Info, format!("Mounting: {}", shown.content));
    // in-flight mount: survives view switches until the spawn below retires it
    TOAST::PERSIST.push(ToastStyle::Info, "Mounting", [shown.clone()]);

    let owned = device.to_path_buf();
    TASKS::spawn_blocking("mount external", move || {
        let result = backend::mount_external(&owned);
        TOAST::pop("Mounting", &shown);

        match result {
            Ok(points) => flight::complete_external_ok(&owned, &points),
            Err(err) => {
                TOAST::notice(
                    ToastStyle::Error,
                    format!("Failed to mount {}: {err}", shown.content),
                );
                flight::complete_external_err(&owned, err);
            }
        }
    });
    Ok(())
}

/// The asynchronous half of [`mount`]: attach `source` on the blocking pool.
/// A mount of the same image already in flight makes this a no-op.
fn submit(source: &Path) -> Result<(), MountError> {
    if flight::begin_dmg(source).is_none() {
        return Ok(());
    }

    let label = short_display(source, None);
    // in-flight mount: survives view switches until the spawn below retires it
    TOAST::PERSIST.push(ToastStyle::Info, "Mounting", [label.clone()]);

    let owned = source.to_path_buf();
    TASKS::spawn_blocking("mount image", move || {
        let result = backend::mount(&owned);
        TOAST::pop("Mounting", &label);

        match result {
            Ok(points) => flight::complete_dmg_ok(&owned, &points, true),
            Err(err) => {
                TOAST::notice(
                    ToastStyle::Error,
                    format!("Failed to mount {}: {err}", label.content),
                );
                flight::complete_dmg_err(&owned, err);
            }
        }
    });
    Ok(())
}
