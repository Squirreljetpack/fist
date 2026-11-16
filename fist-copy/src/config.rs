use std::num::NonZeroUsize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ReflinkMode {
    Auto,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ConflictStrategy {
    Fail,
    Overwrite,
    Skip,
    RenameSuffix,
    Abort,
}

use cba::blaim::ClaimPolicy;

/// What a transfer does when its root destination already exists — for
/// directory sources *and* single-file sources. [`ConflictStrategy`] only
/// governs entries *inside* a merged or copied tree.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RootStrategy {
    /// The existing target is replaced wholesale.
    Overwrite,
    /// The existing target is kept; entries are resolved per-entry by
    /// [`ConflictStrategy`] inside it.
    Merge,
    /// The existing target is left untouched and the transfer lands in
    /// the first free suffixed sibling (`name`, `name_1`, ...), claimed
    /// atomically.
    #[default]
    Rename,
    /// A pre-existing target fails the task.
    Fail,
}

impl RootStrategy {
    /// Converts strategy into the appropriate reservation claim policy.
    pub fn claim_policy(self) -> ClaimPolicy<'static> {
        match self {
            Self::Rename => ClaimPolicy::default(),
            Self::Fail => ClaimPolicy::Strict,
            Self::Overwrite | Self::Merge => ClaimPolicy::Ignore,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferParams {
    pub workers: NonZeroUsize,
    pub preserve_metadata: bool,
    pub reflink: ReflinkMode,
    pub buffer_size: NonZeroUsize,

    pub conflict: ConflictStrategy,
    pub root: RootStrategy,
    /// Removes sources as entries land, turning the transfer into a move.
    pub r#move: bool,
}

impl Default for TransferParams {
    fn default() -> Self {
        Self {
            workers: std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN),
            preserve_metadata: true,
            #[cfg(debug_assertions)]
            reflink: ReflinkMode::Never,
            #[cfg(not(debug_assertions))]
            reflink: ReflinkMode::Auto,
            conflict: ConflictStrategy::Overwrite,
            root: RootStrategy::default(),
            r#move: false,
            buffer_size: NonZeroUsize::new(512 * 1024).expect("static"),
        }
    }
}

/// The config-file-visible subset of [`TransferParams`]: the engine knobs a
/// user configures, without the per-row `conflict`/`root` strategies or the
/// dispatch-time `r#move` flag, which queue rows resolve themselves.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TransferDefaults {
    pub workers: NonZeroUsize,
    pub preserve_metadata: bool,
    pub reflink: ReflinkMode,
    pub buffer_size: NonZeroUsize,
}

impl Default for TransferDefaults {
    fn default() -> Self {
        let params = TransferParams::default();
        Self {
            workers: params.workers,
            preserve_metadata: params.preserve_metadata,
            reflink: params.reflink,
            buffer_size: params.buffer_size,
        }
    }
}

impl TransferParams {
    /// Build a full engine param set from config defaults and the row's
    /// direction. `conflict`/`root` start at the engine defaults; callers
    /// override them from the row's options.
    pub fn from_defaults(
        defaults: &TransferDefaults,
        is_move: bool,
    ) -> Self {
        let engine = TransferParams::default();
        Self {
            workers: defaults.workers,
            preserve_metadata: defaults.preserve_metadata,
            reflink: defaults.reflink,
            buffer_size: defaults.buffer_size,
            conflict: engine.conflict,
            root: engine.root,
            r#move: is_move,
        }
    }
}
