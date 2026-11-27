use crossbeam_channel::{Sender, unbounded};
use dashmap::DashMap;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

enum QueueMessage {
    Process(PathBuf),
    /// Size a path that an in-flight walk owns: a file still needs its own
    /// entry, and only a stat can tell it apart from a directory.
    Classify(PathBuf),
    Shutdown,
}

// ==========================================
// PathTrie Node and Structure Implementation
// ==========================================

#[derive(Default, Debug)]
struct PathTrieNode {
    active: bool,
    deferred: bool,
    active_descendants: usize,
    // BTreeMap handles the O(log N) lookups by the OsString component
    children: BTreeMap<OsString, PathTrieNode>,
}

#[derive(Default, Debug)]
struct PathTrie {
    root: PathTrieNode,
}

impl PathTrie {
    fn is_empty(&self) -> bool {
        self.root.active_descendants == 0 && !self.root.active
    }

    fn insert(
        &mut self,
        path: &Path,
    ) -> Option<PathBuf> {
        let comps: Vec<OsString> = path
            .components()
            .map(|c| c.as_os_str().to_os_string())
            .collect();

        let (became_active, _) = Self::insert_recursive(&mut self.root, &comps);

        if became_active {
            Some(path.to_path_buf())
        } else {
            None
        }
    }

    fn insert_recursive(
        node: &mut PathTrieNode,
        comps: &[OsString],
    ) -> (bool, bool) {
        if node.active || node.deferred {
            return (false, true);
        }

        if comps.is_empty() {
            if node.active_descendants > 0 {
                node.deferred = true;
                // A deferred node overrides previously deferred descendants.
                Self::clear_deferred_descendants(node);
                return (false, true);
            } else {
                node.active = true;
                return (true, true);
            }
        }

        let comp = &comps[0];

        let child = node.children.entry(comp.clone()).or_default();

        let (child_became_active, is_covered) = Self::insert_recursive(child, &comps[1..]);

        if child_became_active {
            node.active_descendants += 1;
        }

        (child_became_active, is_covered)
    }

    fn clear_deferred_descendants(node: &mut PathTrieNode) {
        for child in node.children.values_mut() {
            child.deferred = false;
            Self::clear_deferred_descendants(child);
        }
    }

    fn remove(
        &mut self,
        path: &Path,
    ) -> Option<PathBuf> {
        let comps: Vec<OsString> = path
            .components()
            .map(|c| c.as_os_str().to_os_string())
            .collect();

        let mut queued = None;
        let mut current_path = PathBuf::new();

        Self::remove_recursive(&mut self.root, &comps, &mut current_path, &mut queued);
        queued
    }

    /// Returns `true` if the parent should decrement its `active_descendants` count.
    fn remove_recursive(
        node: &mut PathTrieNode,
        comps: &[OsString],
        current_path: &mut PathBuf,
        queued: &mut Option<PathBuf>,
    ) -> bool {
        if comps.is_empty() {
            // GUARANTEE: The node being removed is always an active leaf node.
            node.active = false;
            return true; // Signal parent to decrement its count
        }

        let comp = &comps[0];
        current_path.push(comp);

        let mut propagate_decrement = false;

        if let Some(child) = node.children.get_mut(comp) {
            propagate_decrement = Self::remove_recursive(child, &comps[1..], current_path, queued);

            // Because active nodes are leaves, if it has no active state,
            // no deferred state, and 0 active descendants, it is perfectly dead.
            if !child.active && !child.deferred && child.active_descendants == 0 {
                node.children.remove(comp);
            }
        }

        current_path.pop();

        if propagate_decrement {
            node.active_descendants -= 1;

            if node.active_descendants == 0 && node.deferred {
                node.deferred = false;
                node.active = true;

                // At this exact moment, all children have naturally pruned themselves.
                // This node is now a strict leaf, ready for processing.
                *queued = Some(current_path.clone());

                return false; // Cascade absorbed. Stop propagating the decrement upward.
            }

            return true; // Keep propagating the decrement to higher ancestors
        }

        false
    }
}

// ==========================================
// Task Management Implementation
// ==========================================

#[derive(Default, Debug)]
struct TaskState {
    active: PathTrie,
    /// Paths awaiting a [`QueueMessage::Classify`] on the worker; counted so a
    /// waiter does not return before their sizes land.
    classifying: usize,
    /// A completion callback is running; waiters hold until it returns so that
    /// `wait` returning means completion has been observed.
    completing: bool,
}

pub type CompletionCallback = Arc<dyn Fn() + Send + Sync>;

struct TaskManager {
    state: Mutex<TaskState>,
    cvar: Condvar,
    sender: Sender<QueueMessage>,
    cancel_token: AtomicBool,
    on_complete: Mutex<Option<CompletionCallback>>,
}

impl TaskManager {
    fn new(sender: Sender<QueueMessage>) -> Self {
        Self {
            state: Mutex::new(TaskState::default()),
            cvar: Condvar::new(),
            sender,
            cancel_token: AtomicBool::new(false),
            on_complete: Mutex::new(None),
        }
    }

    fn add(
        &self,
        path: PathBuf,
        worker_sizes: &Arc<DashMap<PathBuf, u64>>,
    ) {
        let mut state = self.state.lock().unwrap();

        if self.cancel_token.load(Ordering::Relaxed) {
            return;
        }

        if worker_sizes.contains_key(&path) {
            return;
        }

        match state.active.insert(&path) {
            Some(queued_path) => {
                let _ = self.sender.send(QueueMessage::Process(queued_path));
            }
            // the file sizes are not stored under trie jobs
            // but a specifically added file needs its own entry
            None => {
                state.classifying += 1;
                let _ = self.sender.send(QueueMessage::Classify(path));
            }
        }
    }

    fn cancel_and_wait(&self) {
        let mut state = self.state.lock().unwrap();
        self.cancel_token.store(true, Ordering::Relaxed);

        while !state.active.is_empty() || state.classifying > 0 {
            state = self.cvar.wait(state).unwrap();
        }

        self.cancel_token.store(false, Ordering::Relaxed);
    }

    fn wait_until_idle(&self) {
        let mut state = self.state.lock().unwrap();
        while !state.active.is_empty() || state.classifying > 0 || state.completing {
            state = self.cvar.wait(state).unwrap();
        }
    }

    /// Size a path whose subtree an in-flight walk owns. A file is cached here
    /// because the walk records only totals, a directory that gets here
    //// is already covered.
    fn classified(
        &self,
        path: &Path,
        sizes: &DashMap<PathBuf, u64>,
    ) {
        if let Ok(meta) = std::fs::symlink_metadata(path)
            && !meta.is_dir()
        {
            sizes.insert(path.to_path_buf(), meta.len());
        }
        self.state.lock().unwrap().classifying -= 1;
        self.settle();
    }

    /// A task slot was released: wake waiters, and run the completion callback
    /// when no work is left.
    fn settle(&self) {
        let callback = {
            let mut state = self.state.lock().unwrap();

            let is_empty = state.active.is_empty() && state.classifying == 0;
            let is_cancelled = self.cancel_token.load(Ordering::Relaxed);
            let callback = if is_empty && !is_cancelled {
                self.on_complete.lock().unwrap().clone()
            } else {
                None
            };

            if is_empty {
                // nothing else will move the queue off empty; waiters stay put
                // until the callback (if any) has run
                state.completing = callback.is_some();
                self.cvar.notify_all();
            }

            callback
        };

        let Some(callback) = callback else {
            return;
        };
        callback();

        self.state.lock().unwrap().completing = false;
        self.cvar.notify_all();
    }
}

struct TaskGuard {
    manager: Arc<TaskManager>,
    path: PathBuf,
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        let deferred = self.manager.state.lock().unwrap().active.remove(&self.path);
        if let Some(queued_path) = deferred {
            let _ = self.manager.sender.send(QueueMessage::Process(queued_path));
        }
        self.manager.settle();
    }
}

// ==========================================
// Main DirSizeCache Implementation
// ==========================================

pub struct DirSizeCache {
    sizes: Arc<DashMap<PathBuf, u64>>,
    sender: Sender<QueueMessage>,
    manager: Arc<TaskManager>,
    worker_handle: Option<JoinHandle<()>>,
}

impl Default for DirSizeCache {
    fn default() -> Self {
        Self::new()
    }
}

impl DirSizeCache {
    pub fn new() -> Self {
        let sizes = Arc::new(DashMap::with_shard_amount(128));
        let (sender, receiver) = unbounded::<QueueMessage>();
        let manager = Arc::new(TaskManager::new(sender.clone()));

        let worker_sizes = sizes.clone();
        let worker_manager = manager.clone();

        let handle = thread::spawn(move || {
            for message in receiver {
                match message {
                    QueueMessage::Process(path) => {
                        if worker_sizes.contains_key(&path) {
                            continue;
                        }
                        let sizes_ref = worker_sizes.clone();
                        let manager_ref = worker_manager.clone();

                        rayon::spawn(move || {
                            let _guard = TaskGuard {
                                manager: manager_ref.clone(),
                                path: path.clone(),
                            };
                            Self::resolve(&path, &sizes_ref, &manager_ref.cancel_token);
                        });
                    }
                    QueueMessage::Classify(path) => {
                        worker_manager.classified(&path, &worker_sizes);
                    }
                    QueueMessage::Shutdown => {
                        break;
                    }
                }
            }
        });

        Self {
            sizes,
            sender,
            manager,
            worker_handle: Some(handle),
        }
    }

    /// Queue `path` for sizing. Bookkeeping only — the `lstat` and any walk
    /// happen on the pool, so a caller filling a listing never blocks on one.
    pub fn add<P: AsRef<Path>>(
        &self,
        path: P,
    ) {
        self.manager.add(path.as_ref().to_path_buf(), &self.sizes);
    }

    pub fn get_path<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Option<u64> {
        self.sizes.get(path.as_ref()).map(|v| *v)
    }

    pub fn iter(&self) -> impl Iterator<Item = (PathBuf, u64)> + '_ {
        self.sizes
            .iter()
            .map(|entry| (entry.key().clone(), *entry.value()))
    }

    pub fn set_on_complete(
        &self,
        callback: impl Fn() + Send + Sync + 'static,
    ) {
        *self.manager.on_complete.lock().unwrap() = Some(Arc::new(callback));
    }

    pub fn wait(&self) {
        self.manager.wait_until_idle();
    }

    pub fn clear(&self) {
        self.manager.cancel_and_wait();
        self.sizes.clear();
    }

    /// Classify `path` and cache its size. Runs on the pool under a
    /// [`TaskGuard`]: for a file the size is its own length, for a directory it
    /// is the walk in [`Self::compute_size`].
    fn resolve(
        path: &Path,
        sizes: &DashMap<PathBuf, u64>,
        cancel_token: &AtomicBool,
    ) {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if !meta.is_dir() => {
                sizes.insert(path.to_path_buf(), meta.len());
            }
            Ok(_) => {
                Self::compute_size(path, sizes, cancel_token);
            }
            // missing: nothing to cache
            Err(_) => {}
        }
    }

    fn compute_size(
        path: &Path,
        sizes: &DashMap<PathBuf, u64>,
        cancel_token: &AtomicBool,
    ) -> u64 {
        if cancel_token.load(Ordering::Relaxed) {
            return 0;
        }

        if let Some(cached) = sizes.get(path) {
            return *cached;
        }

        let entries: Vec<_> = match std::fs::read_dir(path) {
            Ok(dir) => dir.filter_map(Result::ok).collect(),
            Err(_) => return 0,
        };

        let mut total_size = 0;
        let mut sub_dirs = Vec::new();

        for entry in entries {
            if cancel_token.load(Ordering::Relaxed) {
                return 0;
            }

            if let Ok(ft) = entry.file_type() {
                if ft.is_dir() {
                    sub_dirs.push(entry.path());
                } else if let Ok(m) = entry.metadata() {
                    total_size += m.len();
                }
            }
        }

        let sub_dirs_size: u64 = sub_dirs
            .par_iter()
            .map(|dir| Self::compute_size(dir, sizes, cancel_token))
            .sum();

        let final_size = total_size + sub_dirs_size;

        if !cancel_token.load(Ordering::Relaxed) {
            sizes.insert(path.to_path_buf(), final_size);
        }

        final_size
    }
}

impl Drop for DirSizeCache {
    fn drop(&mut self) {
        self.manager.cancel_and_wait();

        let _ = self.sender.send(QueueMessage::Shutdown);
        if let Some(handle) = self.worker_handle.take() {
            let _ = handle.join();
        }
    }
}
// ==========================================
// Tests
// ==========================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::io::Write;
    use tempfile::TempDir;

    fn setup_test_dir() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let mut f1 = File::create(root.join("file1.txt")).unwrap();
        f1.write_all(&[0; 10]).unwrap();

        let dir_a = root.join("dir_a");
        fs::create_dir(&dir_a).unwrap();

        let mut f2 = File::create(dir_a.join("file2.txt")).unwrap();
        f2.write_all(&[0; 20]).unwrap();

        let dir_b = dir_a.join("dir_b");
        fs::create_dir(&dir_b).unwrap();

        let mut f3 = File::create(dir_b.join("file3.txt")).unwrap();
        f3.write_all(&[0; 30]).unwrap();

        dir
    }

    #[test]
    fn test_single_path_size() {
        let temp_dir = setup_test_dir();
        let cache = DirSizeCache::new();

        cache.add(temp_dir.path());
        cache.wait();

        assert_eq!(cache.get_path(temp_dir.path()), Some(60));
    }

    #[test]
    fn test_sub_directory_sizes_are_cached() {
        let temp_dir = setup_test_dir();
        let cache = DirSizeCache::new();

        cache.add(temp_dir.path());
        cache.wait();

        assert_eq!(cache.get_path(temp_dir.path()), Some(60));

        let dir_a = temp_dir.path().join("dir_a");
        assert_eq!(cache.get_path(&dir_a), Some(50));

        let dir_b = dir_a.join("dir_b");
        assert_eq!(cache.get_path(&dir_b), Some(30));
    }

    #[test]
    fn test_concurrent_stampede() {
        let temp_dir = setup_test_dir();
        let cache = DirSizeCache::new();

        for _ in 0..10 {
            cache.add(temp_dir.path().join("dir_a"));
            cache.add(temp_dir.path());
        }

        cache.wait();

        assert_eq!(cache.get_path(temp_dir.path()), Some(60));
        assert_eq!(cache.get_path(temp_dir.path().join("dir_a")), Some(50));
    }

    #[test]
    fn test_clear_functionality() {
        let temp_dir = setup_test_dir();
        let cache = DirSizeCache::new();

        cache.add(temp_dir.path());
        cache.wait();

        assert_eq!(cache.get_path(temp_dir.path()), Some(60));

        for _ in 0..50 {
            cache.add(temp_dir.path().join("dir_a"));
        }
        cache.clear();

        assert_eq!(cache.get_path(temp_dir.path()), None);

        // cache is reusable
        cache.add(temp_dir.path());
        cache.wait();
        assert_eq!(cache.get_path(temp_dir.path()), Some(60));
    }

    #[test]
    fn test_iter_empty() {
        let cache = DirSizeCache::new();
        assert_eq!(cache.iter().count(), 0);
    }

    #[test]
    fn test_iter_yields_computed_entries() {
        let temp_dir = setup_test_dir();
        let cache = DirSizeCache::new();

        cache.add(temp_dir.path());
        cache.wait();

        let entries: Vec<(PathBuf, u64)> = cache.iter().collect();
        let by_path: BTreeMap<PathBuf, u64> = entries.into_iter().collect();

        assert_eq!(by_path.get(temp_dir.path()).copied(), Some(60));
        assert_eq!(
            by_path.get(&temp_dir.path().join("dir_a")).copied(),
            Some(50)
        );
        assert_eq!(
            by_path
                .get(&temp_dir.path().join("dir_a").join("dir_b"))
                .copied(),
            Some(30)
        );
    }

    #[test]
    fn test_iter_after_clear() {
        let temp_dir = setup_test_dir();
        let cache = DirSizeCache::new();

        cache.add(temp_dir.path());
        cache.wait();
        assert!(cache.iter().count() > 0);

        cache.clear();
        assert_eq!(cache.iter().count(), 0);
    }

    #[test]
    fn test_iter_yields_explicitly_added_file() {
        let temp_dir = setup_test_dir();
        let cache = DirSizeCache::new();

        cache.add(temp_dir.path());
        let explicit_file = temp_dir.path().join("file1.txt");
        cache.add(&explicit_file);
        cache.wait();

        assert_eq!(cache.get_path(&explicit_file), Some(10));

        let entries: Vec<(PathBuf, u64)> = cache.iter().collect();
        let by_path: BTreeMap<PathBuf, u64> = entries.into_iter().collect();

        assert_eq!(by_path.get(&explicit_file).copied(), Some(10));
        let not_stored = temp_dir.path().join("dir_a").join("file2.txt");
        assert_eq!(by_path.get(&not_stored), None);
    }

    #[test]
    fn test_on_complete_callback() {
        use std::sync::atomic::AtomicUsize;

        let temp_dir = setup_test_dir();
        let cache = DirSizeCache::new();
        let called = Arc::new(AtomicUsize::new(0));

        let called_clone = called.clone();
        cache.set_on_complete(move || {
            called_clone.fetch_add(1, Ordering::SeqCst);
        });

        cache.add(temp_dir.path());
        cache.wait();

        assert_eq!(called.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn test_on_complete_not_called_on_clear() {
        use std::sync::atomic::AtomicUsize;

        let temp_dir = setup_test_dir();
        let cache = DirSizeCache::new();
        let called = Arc::new(AtomicUsize::new(0));

        let called_clone = called.clone();
        cache.set_on_complete(move || {
            called_clone.fetch_add(1, Ordering::SeqCst);
        });

        // A tree large enough that the worker cannot drain it before `clear`
        // runs: cancellation is what must suppress the completion callback,
        // not the worker running out of work first.
        let root = temp_dir.path().join("big");
        for d in 0..200 {
            let dir = root.join(format!("d{d}"));
            std::fs::create_dir_all(&dir).unwrap();
            for f in 0..3 {
                std::fs::write(dir.join(format!("f{f}.txt")), [0u8; 64]).unwrap();
            }
        }

        cache.add(&root);
        cache.clear();
        cache.wait();

        assert_eq!(called.load(Ordering::SeqCst), 0);
    }
}
