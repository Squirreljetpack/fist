use std::{path::Path, sync::Arc};

use crate::{abspath::AbsPath, run::item::PathItem};

/// Column context for the picker: the cwd rows display relative to, or `None`
/// for absolute display (the initial cd-mode pane).
#[derive(Clone, Default)]
pub struct RenderCtx(Option<Arc<AbsPath>>);

impl RenderCtx {
    pub fn new(cwd: Option<Arc<AbsPath>>) -> Self {
        Self(cwd)
    }

    /// The cwd to strip for relative display.
    pub fn cwd(&self) -> Option<&Path> {
        self.0.as_deref().map(|p| p.as_ref() as &Path)
    }
}

pub type MMState<'a> = matchmaker::render::MMState<'a, PathItem, RenderCtx>;
