//! Atomic state machine for queue items.
//!
//! Provides the synchronisation primitives used to track item progress across
//! threads: [`QueueItemState`] (the enum), [`QueueItems`] (a matching bitflag
//! set), [`AtomicQueueItemState`] (an `Arc<AtomicU8>` wrapper with typed
//! accessors), and [`QueueItemStatus`] (state + progress + byte-size bundled
//! together). No queue logic lives here.

use std::sync::{
    Arc,
    atomic::{AtomicU8, AtomicU64, Ordering},
};

#[derive(Debug, Clone)]
pub struct QueueItemStatus {
    pub state: AtomicQueueItemState,
    pub progress: Arc<AtomicU8>,
    /// bytes, `NO_SIZE` while unknown
    size: Arc<AtomicU64>,
    /// The in-flight engine task id (`0` = none). An atomic because status
    /// clones are the shared channel between rows and the pump watcher.
    task_id: Arc<AtomicU64>,
}

/// A row has a size only once a probe or the engine reports one: a directory's
/// `st_size` is inode bookkeeping, so it is never shown.
const NO_SIZE: u64 = u64::MAX;

impl Default for QueueItemStatus {
    fn default() -> Self {
        Self {
            state: Default::default(),
            progress: Default::default(),
            size: Arc::new(AtomicU64::new(NO_SIZE)),
            task_id: Default::default(),
        }
    }
}

impl QueueItemStatus {
    /// A row's status with no size yet: rows are created under the queue lock,
    /// so the size is filled off-thread after the row exists.
    pub fn new() -> Self {
        Self::default()
    }

    /// Row size in bytes, or `None` while unknown.
    pub fn size(&self) -> Option<u64> {
        match self.size.load(Ordering::Relaxed) {
            NO_SIZE => None,
            size => Some(size),
        }
    }

    pub fn set_size(
        &self,
        size: Option<u64>,
    ) {
        self.size.store(size.unwrap_or(NO_SIZE), Ordering::Relaxed);
    }

    /// Attaches the engine task id (call right after a successful submit).
    pub fn set_task_id(
        &self,
        id: u64,
    ) {
        self.task_id.store(id, Ordering::Release);
    }

    /// The engine task id, when one was attached.
    pub fn task_id(&self) -> Option<u64> {
        match self.task_id.load(Ordering::Acquire) {
            0 => None,
            id => Some(id),
        }
    }
}

#[repr(u8)]
#[derive(Copy, Clone, Eq, PartialEq, Debug)]
pub enum QueueItemState {
    Pending = 0,
    PendingErr = 1,
    Started = 2,
    CompleteOk = 3,
    CompleteErr = 4,
}

bitflags::bitflags! {
    /// Queue item states. Mirrors [`QueueItemState`] exactly.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct QueueItems: u8 {
        const Pending = 1 << 0;
        const PendingErr = 1 << 1;
        const Started = 1 << 2;
        const CompleteOk = 1 << 3;
        const CompleteErr = 1 << 4;
    }
}

impl QueueItemState {
    /// The clearing bitflag for this state.
    pub fn to_bitflag(&self) -> QueueItems {
        match self {
            Self::Pending => QueueItems::Pending,
            Self::PendingErr => QueueItems::PendingErr,
            Self::Started => QueueItems::Started,
            Self::CompleteOk => QueueItems::CompleteOk,
            Self::CompleteErr => QueueItems::CompleteErr,
        }
    }
}

#[derive(Default, Debug, Clone)]
pub struct AtomicQueueItemState {
    state: Arc<AtomicU8>,
}

impl AtomicQueueItemState {
    pub fn new() -> Self {
        Self {
            state: Arc::new(AtomicU8::new(0)),
        }
    }

    #[inline]
    pub fn load(&self) -> QueueItemState {
        Self::decode(self.state.load(Ordering::Acquire))
    }

    #[inline]
    pub fn store(
        &self,
        value: QueueItemState,
    ) {
        self.state.store(value as u8, Ordering::Release);
    }

    #[inline]
    pub fn compare_exchange(
        &self,
        current: QueueItemState,
        new: QueueItemState,
    ) -> Result<QueueItemState, QueueItemState> {
        self.state
            .compare_exchange(
                current as u8,
                new as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map(Self::decode)
            .map_err(Self::decode)
    }

    #[inline]
    pub fn is_started(&self) -> bool {
        matches!(self.load(), QueueItemState::Started)
    }

    pub fn is_complete(&self) -> bool {
        matches!(
            self.load(),
            QueueItemState::CompleteOk | QueueItemState::CompleteErr
        )
    }

    #[inline]
    pub fn is_pending(&self) -> bool {
        matches!(self.load(), QueueItemState::Pending)
    }

    #[inline]
    pub fn is_error(&self) -> bool {
        matches!(
            self.load(),
            QueueItemState::PendingErr | QueueItemState::CompleteErr
        )
    }

    #[inline(always)]
    fn decode(v: u8) -> QueueItemState {
        match v {
            0 => QueueItemState::Pending,
            1 => QueueItemState::PendingErr,
            2 => QueueItemState::Started,
            3 => QueueItemState::CompleteOk,
            _ => QueueItemState::CompleteErr,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The clearing bitflag of a state is its discriminant shifted into a bit
    /// position (identity mapping), so the two cannot drift apart.
    #[test]
    fn bitflag_round_trip() {
        for state in [
            QueueItemState::Pending,
            QueueItemState::PendingErr,
            QueueItemState::Started,
            QueueItemState::CompleteOk,
            QueueItemState::CompleteErr,
        ] {
            assert_eq!(state.to_bitflag().bits(), 1u8 << (state as u8));
        }

        let flags = [
            QueueItems::Pending,
            QueueItems::PendingErr,
            QueueItems::Started,
            QueueItems::CompleteOk,
            QueueItems::CompleteErr,
        ];
        for (i, flag) in flags.iter().enumerate() {
            assert_eq!(flag.bits(), 1u8 << i);
        }
    }
}
