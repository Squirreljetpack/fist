use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        Arc, Condvar, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::JoinHandle,
};
#[cfg(debug_assertions)]
use std::{sync::OnceLock, time::Duration};

use crate::{
    abspath::AbsPath,
    run::{FsAction, item::EntryKind, state::GLOBAL},
};
use fist_types::icons::dir_icon_override;

const WORKER_COUNT: usize = 4;
const MAX_PENDING_JOBS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeTarget {
    /// Known directory: only check whether it is empty.
    DirEmpty,
    /// Unknown entry kind: resolve `EntryKind` via `lstat`/`stat`, and if it is
    /// a directory and `check_dir_empty` is true, also check emptiness.
    Entry { check_dir_empty: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// Dropped by back-pressure before completion; reset item state to `Unknown`.
    Dropped,
    /// Known directory emptiness result.
    DirEmpty(bool),
    /// Resolved entry kind (and directory emptiness when `kind.is_dir()`).
    Entry { kind: EntryKind, is_empty: bool },
}

pub type ProbeResult = (u32, AbsPath, ProbeOutcome);

type ProbeFn = Arc<dyn Fn(&Path, ProbeTarget) -> ProbeOutcome + Send + Sync>;

struct Job {
    id: u32,
    path: AbsPath,
    target: ProbeTarget,
    generation: u64,
}

struct QueueState {
    jobs: Mutex<VecDeque<Job>>,
    cvar: Condvar,
    results: Mutex<Vec<ProbeResult>>,
    flush_pending: AtomicBool,
    generation: AtomicU64,
    shutdown: AtomicBool,
    probe: ProbeFn,
    notify: Arc<dyn Fn() + Send + Sync>,
}

pub struct DirProbeQueue {
    state: Arc<QueueState>,
    max_pending: usize,
    workers: Vec<JoinHandle<()>>,
}

impl DirProbeQueue {
    pub fn new(
        worker_count: usize,
        max_pending: usize,
        probe: ProbeFn,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let state = Arc::new(QueueState {
            jobs: Mutex::new(VecDeque::new()),
            cvar: Condvar::new(),
            results: Mutex::new(Vec::new()),
            flush_pending: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
            probe,
            notify,
        });

        let mut workers = Vec::with_capacity(worker_count);
        for i in 0..worker_count {
            let st = Arc::clone(&state);
            let handle = std::thread::Builder::new()
                .name(format!("dir-probe-{i}"))
                .spawn(move || worker_loop(st))
                .expect("failed to spawn dir-probe worker");
            workers.push(handle);
        }

        Self {
            state,
            max_pending: max_pending.max(1),
            workers,
        }
    }

    pub fn enqueue(
        &self,
        id: u32,
        path: AbsPath,
        target: ProbeTarget,
    ) {
        let generation = self.state.generation.load(Ordering::Acquire);
        let mut dropped = Vec::new();
        {
            let mut jobs = self.state.jobs.lock().unwrap();
            jobs.push_back(Job {
                id,
                path,
                target,
                generation,
            });
            while jobs.len() > self.max_pending {
                if let Some(old) = jobs.pop_front()
                    && old.generation == generation
                {
                    dropped.push((old.id, old.path, ProbeOutcome::Dropped));
                }
            }
            self.state.cvar.notify_one();
        }
        if !dropped.is_empty() {
            {
                let mut results = self.state.results.lock().unwrap();
                results.extend(dropped);
            }
            trigger_notify(&self.state);
        }
    }

    pub fn take_results(&self) -> Vec<ProbeResult> {
        let mut guard = self.state.results.lock().unwrap();
        let batch = std::mem::take(&mut *guard);
        self.state.flush_pending.store(false, Ordering::Release);
        batch
    }

    pub fn bump_generation(&self) {
        self.state.generation.fetch_add(1, Ordering::AcqRel);
        self.state.jobs.lock().unwrap().clear();
        let mut results = self.state.results.lock().unwrap();
        results.clear();
        self.state.flush_pending.store(false, Ordering::Release);
    }
}

impl Drop for DirProbeQueue {
    fn drop(&mut self) {
        self.state.shutdown.store(true, Ordering::Release);
        self.state.cvar.notify_all();
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

fn trigger_notify(state: &QueueState) {
    if !state.flush_pending.swap(true, Ordering::AcqRel) {
        (state.notify)();
    }
}

fn worker_loop(state: Arc<QueueState>) {
    loop {
        let job = {
            let mut jobs = state.jobs.lock().unwrap();
            while jobs.is_empty() && !state.shutdown.load(Ordering::Acquire) {
                jobs = state.cvar.wait(jobs).unwrap();
            }
            if state.shutdown.load(Ordering::Acquire) {
                break;
            }
            jobs.pop_back().unwrap()
        };

        if job.generation != state.generation.load(Ordering::Acquire) {
            continue;
        }

        let outcome = (state.probe)(&job.path.inner(), job.target);

        if job.generation != state.generation.load(Ordering::Acquire) {
            continue;
        }

        {
            let mut results = state.results.lock().unwrap();
            results.push((job.id, job.path, outcome));
        }
        trigger_notify(&state);
    }
}

fn is_dir_empty(path: &Path) -> bool {
    std::fs::read_dir(path)
        .map(|mut d| d.next().is_none())
        .unwrap_or(false)
}

fn default_probe(
    path: &Path,
    target: ProbeTarget,
) -> ProbeOutcome {
    #[cfg(debug_assertions)]
    {
        static DEBUG_DELAY: OnceLock<Option<Duration>> = OnceLock::new();
        let delay = DEBUG_DELAY.get_or_init(|| {
            std::env::var("FIST_DEBUG_DIR_PROBE_DELAY_MS")
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|&ms| ms > 0)
                .map(Duration::from_millis)
        });
        if let Some(d) = delay {
            std::thread::sleep(*d);
        }
    }

    match target {
        ProbeTarget::DirEmpty => ProbeOutcome::DirEmpty(is_dir_empty(path)),
        ProbeTarget::Entry { check_dir_empty } => {
            let kind = EntryKind::probe(path);
            let is_empty = check_dir_empty
                && kind.is_dir()
                && dir_icon_override(path).is_none()
                && is_dir_empty(path);
            ProbeOutcome::Entry { kind, is_empty }
        }
    }
}

static PROBE: LazyLock<DirProbeQueue> = LazyLock::new(|| {
    DirProbeQueue::new(
        WORKER_COUNT,
        MAX_PENDING_JOBS,
        Arc::new(default_probe),
        Arc::new(|| GLOBAL::send_action(FsAction::ApplyDirStates)),
    )
});

pub fn enqueue(
    id: u32,
    path: AbsPath,
    target: ProbeTarget,
) {
    PROBE.enqueue(id, path, target);
}

pub fn take_results() -> Vec<ProbeResult> {
    PROBE.take_results()
}

pub fn bump_generation() {
    PROBE.bump_generation();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicBool, AtomicUsize},
        time::Duration,
    };

    /// Block until the gated worker is inside its probe (bounded, fail-fast),
    /// replacing sleep-based timing assumptions.
    fn wait_until_entered(entered: &AtomicBool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !entered.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            entered.load(Ordering::Acquire),
            "dir-probe worker never entered the gate probe"
        );
    }

    #[test]
    fn lifo_order_and_coalesced_notify() {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let gate_probe = Arc::clone(&gate);
        let order = Arc::new(Mutex::new(Vec::new()));
        let order_probe = Arc::clone(&order);
        let notifies = Arc::new(AtomicUsize::new(0));
        let notifies_cb = Arc::clone(&notifies);

        let entered = Arc::new(AtomicBool::new(false));
        let entered_probe = Arc::clone(&entered);

        let q = DirProbeQueue::new(
            1,
            16,
            Arc::new(move |p, _| {
                entered_probe.store(true, Ordering::Release);
                let (lock, cvar) = &*gate_probe;
                let mut open = lock.lock().unwrap();
                while !*open {
                    open = cvar.wait(open).unwrap();
                }
                order_probe
                    .lock()
                    .unwrap()
                    .push(p.to_string_lossy().into_owned());
                ProbeOutcome::DirEmpty(true)
            }),
            Arc::new(move || {
                notifies_cb.fetch_add(1, Ordering::AcqRel);
            }),
        );

        // Block the single worker inside the gate probe before queueing more,
        // so the remaining jobs are guaranteed to be popped LIFO.
        q.enqueue(0, AbsPath::new("/gate"), ProbeTarget::DirEmpty);
        wait_until_entered(&entered);

        q.enqueue(1, AbsPath::new("/first"), ProbeTarget::DirEmpty);
        q.enqueue(2, AbsPath::new("/second"), ProbeTarget::DirEmpty);
        q.enqueue(3, AbsPath::new("/third"), ProbeTarget::DirEmpty);

        {
            let (lock, cvar) = &*gate;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }

        // Wait for all 4 results to land: the result push lags the probe-side
        // `order` push (generation check + lock in between), so waiting on
        // `order` alone would race the `take_results` and notify asserts below.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while q.state.results.lock().unwrap().len() < 4 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }

        let expected: Vec<String> = ["/gate", "/third", "/second", "/first"]
            .into_iter()
            .map(|path| AbsPath::new(path).to_string_lossy().into_owned())
            .collect();
        assert_eq!(*order.lock().unwrap(), expected);
        // Multiple completions before take_results coalesce to one notify.
        assert_eq!(notifies.load(Ordering::Acquire), 1);

        let batch = q.take_results();
        assert_eq!(batch.len(), 4);
        assert!(
            batch
                .iter()
                .all(|(_, _, res)| *res == ProbeOutcome::DirEmpty(true))
        );

        // After draining, another completion notifies again. Waiting on the
        // notify counter (not `order`) is deterministic: the worker pushes
        // the result before triggering the notify on the same thread.
        q.enqueue(4, AbsPath::new("/fourth"), ProbeTarget::DirEmpty);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while notifies.load(Ordering::Acquire) < 2 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(notifies.load(Ordering::Acquire), 2);
    }

    #[test]
    fn stale_generation_is_skipped() {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let gate_probe = Arc::clone(&gate);
        let ran = Arc::new(Mutex::new(Vec::new()));
        let ran_probe = Arc::clone(&ran);

        let entered = Arc::new(AtomicBool::new(false));
        let entered_probe = Arc::clone(&entered);

        let q = DirProbeQueue::new(
            1,
            16,
            Arc::new(move |p, _| {
                entered_probe.store(true, Ordering::Release);
                let (lock, cvar) = &*gate_probe;
                let mut open = lock.lock().unwrap();
                while !*open {
                    open = cvar.wait(open).unwrap();
                }
                ran_probe
                    .lock()
                    .unwrap()
                    .push(p.to_string_lossy().into_owned());
                ProbeOutcome::DirEmpty(true)
            }),
            Arc::new(|| {}),
        );

        // Hold the worker mid-probe so the generation bump lands while the
        // job is in flight, not just queued.
        q.enqueue(0, AbsPath::new("/in-flight"), ProbeTarget::DirEmpty);
        wait_until_entered(&entered);
        q.enqueue(1, AbsPath::new("/queued-old"), ProbeTarget::DirEmpty);

        q.bump_generation();

        {
            let (lock, cvar) = &*gate;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }

        q.enqueue(2, AbsPath::new("/fresh"), ProbeTarget::DirEmpty);
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while q.state.results.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }

        let batch = q.take_results();
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].0, 2);
        assert_eq!(batch[0].1, AbsPath::new("/fresh"));
        assert!(!ran.lock().unwrap().contains(&"/queued-old".to_string()));
    }

    #[test]
    fn backpressure_drops_oldest_as_none_and_notifies() {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let gate_probe = Arc::clone(&gate);
        let notifies = Arc::new(AtomicUsize::new(0));
        let notifies_cb = Arc::clone(&notifies);

        let entered = Arc::new(AtomicBool::new(false));
        let entered_probe = Arc::clone(&entered);

        let q = DirProbeQueue::new(
            1,
            2,
            Arc::new(move |_, _| {
                entered_probe.store(true, Ordering::Release);
                let (lock, cvar) = &*gate_probe;
                let mut open = lock.lock().unwrap();
                while !*open {
                    open = cvar.wait(open).unwrap();
                }
                ProbeOutcome::DirEmpty(true)
            }),
            Arc::new(move || {
                notifies_cb.fetch_add(1, Ordering::AcqRel);
            }),
        );

        // First job occupies the single worker behind the gate; only then is
        // the overflow path guaranteed to evict the queued jobs, not /busy.
        q.enqueue(0, AbsPath::new("/busy"), ProbeTarget::DirEmpty);
        wait_until_entered(&entered);

        // Enqueue 3 more with max_pending = 2 -> id 1 must be evicted as Dropped.
        q.enqueue(1, AbsPath::new("/old"), ProbeTarget::DirEmpty);
        q.enqueue(2, AbsPath::new("/mid"), ProbeTarget::DirEmpty);
        q.enqueue(3, AbsPath::new("/new"), ProbeTarget::DirEmpty);

        assert_eq!(notifies.load(Ordering::Acquire), 1);
        let dropped = q.take_results();
        assert_eq!(
            dropped,
            vec![(1, AbsPath::new("/old"), ProbeOutcome::Dropped)]
        );

        {
            let (lock, cvar) = &*gate;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }

        let mut remaining = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while remaining.len() < 3 && std::time::Instant::now() < deadline {
            remaining.extend(q.take_results());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(remaining.len(), 3);
    }
}
