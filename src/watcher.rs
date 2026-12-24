use crate::run::action::FsAction;
use crate::run::state::{TOAST, ToastStyle};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use matchmaker::{action::Action, event::RenderSender, message::RenderCommand, nucleo::Span};
use notify::{
    Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as NotifyWatcher,
    event::ModifyKind,
};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::mpsc;

// ----------------- WatcherMessage -----------------
#[derive(Debug)]
pub enum WatcherMessage {
    Switch(Vec<PathBuf>, WatchOptions),
    /// Watch a directory whose event storms must still produce reloads:
    /// thrash throttling stays disabled and the watch stays nonrecursive
    /// until the watcher pauses or is switched to a path outside the
    /// directory. Debouncing still collapses event storms into single
    /// reloads.
    MustWatch(PathBuf),
    Reload(Vec<PathBuf>),
    Pause,
}

// ----------------- WatchOptions -----------------
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WatchOptions {
    /// Show hidden files (true = do not filter; false = drop events if any component relative to root starts with '.')
    pub hidden: bool,
    /// Hide ignored files (true = drop events matching .gitignore; false = do not filter)
    pub ignore: bool,
    /// Recursive mode (true = Recursive, false = NonRecursive)
    pub recursive: bool,
}

/// Path that `notify` should actually register.
///
/// macOS `FSEvents` (the `RecommendedWatcher` backend) canonicalizes the
/// watched path for event matching but hands the original path to the OS
/// stream, and the OS reports events under real paths. Registering a path
/// that contains a symlink therefore never matches the link target's events.
/// Resolve it first; the same resolved path is used as the filter and
/// gitignore root so event paths line up. This also matches the directory
/// walker: the `ignore` crate canonicalizes its search root when building
/// parent `.gitignore` matchers, so both ends filter against real paths.
fn watch_root(path: PathBuf) -> PathBuf {
    path.canonicalize().unwrap_or(path)
}

pub fn build_gitignore(root: &Path) -> Gitignore {
    let mut builder = GitignoreBuilder::new(root);
    let mut curr = Some(root);
    let mut gitignores = Vec::new();
    while let Some(dir) = curr {
        let gi = dir.join(".gitignore");
        if gi.is_file() {
            gitignores.push(gi);
        }
        if dir.join(".git").exists() {
            break;
        }
        curr = dir.parent();
    }
    for gi in gitignores.into_iter().rev() {
        let _ = builder.add(&gi);
    }
    builder.build().unwrap_or_else(|_| Gitignore::empty())
}

fn is_path_ignored(
    path: &Path,
    roots: &[PathBuf],
    gitignores: &[Gitignore],
    options: &WatchOptions,
) -> bool {
    if !options.hidden {
        let rel = roots
            .iter()
            .filter_map(|root| {
                path.strip_prefix(root)
                    .ok()
                    .map(|rel| (root.as_os_str().len(), rel))
            })
            .max_by_key(|(len, _)| *len)
            .map(|(_, rel)| rel)
            .unwrap_or(path);
        if rel
            .components()
            .any(|c| c.as_os_str().to_str().is_some_and(|s| s.starts_with('.')))
        {
            return true;
        }
    }
    if options.ignore {
        for (root, gi) in roots.iter().zip(gitignores) {
            // `matched_path_or_any_parents` panics on paths outside the
            // matcher root; event paths are canonical, so only match the
            // ones that sit under the watched root.
            if path.starts_with(root)
                && gi
                    .matched_path_or_any_parents(path, path.is_dir())
                    .is_ignore()
            {
                return true;
            }
        }
    }
    false
}

// ----------------- WatcherConfig -----------------
/// Thrash throttle: when `count` or more filesystem events land within
/// `duration`, the watcher stops emitting reloads until the filesystem has
/// been quiet for `resume_delay`, then emits one authoritative reload.
/// Bounds recompute storms
/// (auto-save, periodic build output).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ThrashSetting {
    /// Number of events within `duration` that trips the throttle.
    pub count: usize,
    /// Sliding window for counting events.
    #[serde(with = "serde_duration_ms")]
    pub duration_ms: Duration,
    /// Quiet period after the last event before processing resumes.
    #[serde(with = "serde_duration_ms")]
    pub resume_delay_ms: Duration,
}

impl Default for ThrashSetting {
    fn default() -> Self {
        Self {
            count: 5,
            duration_ms: Duration::from_millis(5000),
            resume_delay_ms: Duration::from_millis(10000),
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WatcherConfig {
    /// Filesystem poll interval
    #[serde(with = "serde_duration_ms")]
    pub fs_poll_ms: Duration,
    /// Drop events within this interval
    #[serde(with = "serde_duration_ms")]
    pub debounce_ms: Duration,
    /// Maximum number of directories watched at once; extra paths are dropped.
    pub max_watched_dirs: usize,
    /// Event-storm throttle (see [`ThrashSetting`])
    #[serde(default)]
    pub thrash_threshold: ThrashSetting,
}

impl Default for WatcherConfig {
    fn default() -> Self {
        Self {
            fs_poll_ms: Duration::from_secs(2),
            debounce_ms: Duration::from_millis(100),
            max_watched_dirs: 128,
            thrash_threshold: Default::default(),
        }
    }
}

// ----------------- Watcher -----------------
pub struct FsWatcher {
    path_rx: mpsc::UnboundedReceiver<WatcherMessage>,
    path_tx: mpsc::UnboundedSender<WatcherMessage>,
    pub config: WatcherConfig,
    render_tx: RenderSender<FsAction>,
}

pub type WatcherSender = mpsc::UnboundedSender<WatcherMessage>;

impl FsWatcher {
    /// Creates a new Watcher.
    pub fn new(
        config: WatcherConfig,
        render_tx: RenderSender<FsAction>,
    ) -> (Self, WatcherSender) {
        let (path_tx, path_rx) = mpsc::unbounded_channel();
        let watcher_struct = Self {
            path_rx,
            path_tx: path_tx.clone(),
            config,
            render_tx,
        };
        (watcher_struct, path_tx)
    }

    // start watcher, returning a handle
    pub fn start_watcher(&self) -> Result<RecommendedWatcher, notify::Error> {
        let watcher_tx = self.path_tx.clone();
        let notify_config = Config::default().with_poll_interval(self.config.fs_poll_ms);

        RecommendedWatcher::new(
            move |res: Result<Event, notify::Error>| {
                if let Ok(event) = res {
                    match event.kind {
                        EventKind::Create(_)
                        | EventKind::Modify(ModifyKind::Name(_))
                        | EventKind::Remove(_) => {
                            log::debug!("WatcherEvent: {:?} paths: {:?}", event.kind, event.paths);
                            let _ = watcher_tx.send(WatcherMessage::Reload(event.paths));
                        }
                        _ => {}
                    }
                }
            },
            notify_config,
        )
    }

    /// Start the filesystem watcher on a separate blocking worker thread for
    /// OS watch registration/path checks, and an async task for debounce and
    /// thrash-throttle timers.
    pub fn spawn(self) -> notify::Result<()> {
        let watcher = self.start_watcher()?;
        let (timer_tx, timer_rx) = mpsc::unbounded_channel();

        let worker = WatcherWorker {
            path_rx: self.path_rx,
            timer_tx,
            watcher,
            current_paths: Vec::new(),
            must_watch: None,
            current_options: None,
            current_gitignores: Vec::new(),
            is_paused: true,
            pending: None,
            max_watched_dirs: self.config.max_watched_dirs,
        };

        std::thread::Builder::new()
            .name("fs-watcher".into())
            .spawn(move || worker.run())
            .map_err(notify::Error::io)?;

        let config = self.config;
        let render_tx = self.render_tx;
        tokio::spawn(async move {
            run_timer_loop(config, render_tx, timer_rx).await;
        });
        Ok(())
    }
}

enum TimerMessage {
    MustWatch,
    Switched { reset: bool, must_watch: bool },
    Pause,
    Reload,
}

struct WatcherWorker {
    path_rx: mpsc::UnboundedReceiver<WatcherMessage>,
    timer_tx: mpsc::UnboundedSender<TimerMessage>,
    watcher: RecommendedWatcher,
    current_paths: Vec<PathBuf>,
    must_watch: Option<PathBuf>,
    current_options: Option<WatchOptions>,
    current_gitignores: Vec<Gitignore>,
    is_paused: bool,
    pending: Option<WatcherMessage>,
    max_watched_dirs: usize,
}

impl WatcherWorker {
    fn run(mut self) {
        while let Some(msg) = self.next_message() {
            if !self.handle_message(msg) {
                break;
            }
        }
    }

    fn next_message(&mut self) -> Option<WatcherMessage> {
        let mut msg = self
            .pending
            .take()
            .or_else(|| self.path_rx.blocking_recv())?;

        // Drop intermediate queued Switch targets when navigation jumps ahead while
        // the previous watch/canonicalize call was blocked.
        while let WatcherMessage::Switch(_, _) = &msg {
            match self.path_rx.try_recv() {
                Ok(next @ WatcherMessage::Switch(_, _)) => msg = next,
                Ok(next @ WatcherMessage::Pause) => {
                    msg = next;
                    break;
                }
                Ok(other) => {
                    self.pending = Some(other);
                    break;
                }
                Err(_) => break,
            }
        }

        Some(msg)
    }

    fn handle_message(
        &mut self,
        msg: WatcherMessage,
    ) -> bool {
        let timer_msg = match msg {
            WatcherMessage::MustWatch(path) => {
                self.must_watch = Some(watch_root(path));
                TimerMessage::MustWatch
            }
            WatcherMessage::Switch(new_path, options) => self.switch_watch(new_path, options),
            WatcherMessage::Pause => {
                if !self.is_paused {
                    for old_path in &self.current_paths {
                        let _ = self.watcher.unwatch(old_path);
                    }
                    self.is_paused = true;
                }
                self.must_watch = None;
                TimerMessage::Pause
            }
            WatcherMessage::Reload(paths) => {
                if self.is_paused || self.current_paths.is_empty() {
                    return true;
                }
                let Some(options) = &self.current_options else {
                    return true;
                };
                if !paths.is_empty()
                    && paths.iter().all(|p| {
                        is_path_ignored(p, &self.current_paths, &self.current_gitignores, options)
                    })
                {
                    return true;
                }
                TimerMessage::Reload
            }
        };

        self.timer_tx.send(timer_msg).is_ok()
    }

    fn switch_watch(
        &mut self,
        mut new_paths: Vec<PathBuf>,
        options: WatchOptions,
    ) -> TimerMessage {
        new_paths = new_paths.into_iter().map(watch_root).collect();
        new_paths.sort();
        new_paths.dedup();
        if new_paths.len() > self.max_watched_dirs {
            log::warn!(
                "Too many watched directories ({}); limiting to {}",
                new_paths.len(),
                self.max_watched_dirs
            );
            new_paths.truncate(self.max_watched_dirs);
        }
        let same_paths = self.current_paths == new_paths;

        let mode_for = |path: &Path| {
            if self
                .must_watch
                .as_ref()
                .is_some_and(|mw| path.starts_with(mw))
            {
                RecursiveMode::NonRecursive
            } else if options.recursive {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            }
        };

        if !same_paths {
            if !self.is_paused {
                for old_path in &self.current_paths {
                    let _ = self.watcher.unwatch(old_path);
                }
            }
            for new_path in &new_paths {
                let _ = self.watcher.watch(new_path, mode_for(new_path));
                log::debug!("Watching: {:?}", new_path);
            }
            self.is_paused = new_paths.is_empty();
            self.current_paths = new_paths;
        } else if self.is_paused {
            if !self.current_paths.is_empty() {
                for path in &self.current_paths {
                    let _ = self.watcher.watch(path, mode_for(path));
                }
                self.is_paused = false;
            }
        } else if self.current_options.as_ref().map(|o| o.recursive) != Some(options.recursive) {
            for path in &self.current_paths {
                let _ = self.watcher.unwatch(path);
                let _ = self.watcher.watch(path, mode_for(path));
            }
        }

        if self
            .must_watch
            .as_ref()
            .is_some_and(|mw| !self.current_paths.iter().any(|p| p.starts_with(mw)))
        {
            self.must_watch = None;
        }

        self.current_gitignores = if options.ignore {
            self.current_paths
                .iter()
                .map(|p| build_gitignore(p))
                .collect()
        } else {
            Vec::new()
        };
        self.current_options = Some(options);

        TimerMessage::Switched {
            reset: !same_paths,
            must_watch: self.must_watch.is_some(),
        }
    }
}

fn emit_reload(render_tx: &RenderSender<FsAction>) {
    let _ = render_tx.send(RenderCommand::Action(Action::Custom(FsAction::SaveInput)));
    let _ = render_tx.send(RenderCommand::Action(Action::Custom(FsAction::Reload)));
}

async fn run_timer_loop(
    config: WatcherConfig,
    render_tx: RenderSender<FsAction>,
    mut timer_rx: mpsc::UnboundedReceiver<TimerMessage>,
) {
    const FAR_FUTURE: Duration = Duration::from_secs(3600 * 24 * 365);
    let far_future = || tokio::time::Instant::now() + FAR_FUTURE;

    let debounce_timer = tokio::time::sleep(FAR_FUTURE);
    tokio::pin!(debounce_timer);
    let mut pending_reload = false;

    // thrash throttle: raw event timestamps within the sliding window, plus a
    // resume timer that is (re)armed on every event while throttled — so it
    // fires resume_delay after the FS goes quiet, and the settle reload is the
    // one authoritative recompute per storm.
    let thrash = config.thrash_threshold;
    let mut events: VecDeque<tokio::time::Instant> = VecDeque::new();
    let resume_timer = tokio::time::sleep(FAR_FUTURE);
    tokio::pin!(resume_timer);
    let mut throttled = false;
    let mut must_watch = false;

    loop {
        tokio::select! {
            msg = timer_rx.recv() => {
                let Some(msg) = msg else { break };
                match msg {
                    TimerMessage::MustWatch => {
                        must_watch = true;
                        throttled = false;
                        pending_reload = false;
                        events.clear();
                        resume_timer.as_mut().reset(far_future());
                    }
                    TimerMessage::Switched { reset, must_watch: mw } => {
                        must_watch = mw;
                        if reset {
                            pending_reload = false;
                            events.clear();
                            throttled = false;
                            debounce_timer.as_mut().reset(far_future());
                            resume_timer.as_mut().reset(far_future());
                        }
                    }
                    TimerMessage::Pause => {
                        must_watch = false;
                        pending_reload = false;
                        debounce_timer.as_mut().reset(far_future());
                    }
                    TimerMessage::Reload => {
                        let now = tokio::time::Instant::now();
                        if must_watch {
                            pending_reload = true;
                            debounce_timer.as_mut().reset(now + config.debounce_ms);
                        } else if throttled {
                            resume_timer.as_mut().reset(now + thrash.resume_delay_ms);
                        } else {
                            pending_reload = true;
                            debounce_timer.as_mut().reset(now + config.debounce_ms);
                        }
                    }
                }
            }
            _ = &mut debounce_timer, if pending_reload && !throttled => {
                pending_reload = false;
                debounce_timer.as_mut().reset(far_future());

                let now = tokio::time::Instant::now();
                while events.front().is_some_and(|t| now - *t > thrash.duration_ms) {
                    events.pop_front();
                }
                events.push_back(now);

                if !must_watch && events.len() >= thrash.count {
                    log::debug!(
                        "Watcher throttling: {} reloads in {:?}",
                        events.len(),
                        thrash.duration_ms
                    );
                    throttled = true;
                    resume_timer.as_mut().reset(now + thrash.resume_delay_ms);
                    TOAST::replace(
                        ToastStyle::Normal,
                        "file watcher",
                        Span::styled("paused", ToastStyle::Warning),
                    );
                    continue;
                }

                emit_reload(&render_tx);
            }
            _ = &mut resume_timer, if throttled => {
                // the FS settled after a storm: one authoritative reload
                throttled = false;
                events.clear();
                resume_timer.as_mut().reset(far_future());

                TOAST::replace(
                    ToastStyle::Normal,
                    "file watcher",
                    Span::styled("resumed", ToastStyle::Warning),
                );

                emit_reload(&render_tx);
            }
        }
    }
}

// ----------- SERDE ----------------------

pub mod serde_duration_ms {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::time::Duration;

    pub fn serialize<S>(
        duration: &Duration,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let ms = duration.as_millis() as u64;
        serializer.serialize_u64(ms)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Duration, D::Error>
    where
        D: Deserializer<'de>,
    {
        let ms = u64::deserialize(deserializer)?;
        Ok(Duration::from_millis(ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_thrash_prevention_throttles_repeated_events_on_same_directory() {
        let (render_tx, mut render_rx) = mpsc::unbounded_channel();
        let config = WatcherConfig {
            fs_poll_ms: Duration::from_millis(100),
            debounce_ms: Duration::from_millis(20),
            max_watched_dirs: 128,
            thrash_threshold: ThrashSetting {
                count: 3,
                duration_ms: Duration::from_millis(1000),
                resume_delay_ms: Duration::from_millis(150),
            },
        };

        let (watcher, tx) = FsWatcher::new(config, render_tx);
        watcher.spawn().unwrap();

        let temp_dir = std::env::temp_dir();
        tx.send(WatcherMessage::Switch(
            vec![temp_dir.clone()],
            WatchOptions::default(),
        ))
        .unwrap();

        // 1st reload: debounces and emits reload
        tx.send(WatcherMessage::Reload(vec![])).unwrap();
        let cmd1 = tokio::time::timeout(Duration::from_millis(100), render_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            cmd1,
            RenderCommand::Action(Action::Custom(FsAction::SaveInput))
        ));
        let cmd2 = tokio::time::timeout(Duration::from_millis(100), render_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            cmd2,
            RenderCommand::Action(Action::Custom(FsAction::Reload))
        ));
        // Application reload populates and sends Switch for the same directory:
        tx.send(WatcherMessage::Switch(
            vec![temp_dir.clone()],
            WatchOptions::default(),
        ))
        .unwrap();

        // 2nd reload: debounces and emits reload
        tx.send(WatcherMessage::Reload(vec![])).unwrap();
        let _ = tokio::time::timeout(Duration::from_millis(100), render_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let _ = tokio::time::timeout(Duration::from_millis(100), render_rx.recv())
            .await
            .unwrap()
            .unwrap();
        tx.send(WatcherMessage::Switch(
            vec![temp_dir.clone()],
            WatchOptions::default(),
        ))
        .unwrap();

        // 3rd reload: trips thrash threshold (count = 3). Reload is throttled!
        tx.send(WatcherMessage::Reload(vec![])).unwrap();
        // Should NOT emit reload within 100ms
        let throttled_check =
            tokio::time::timeout(Duration::from_millis(80), render_rx.recv()).await;
        assert!(
            throttled_check.is_err(),
            "Expected watcher to be throttled, but received: {:?}",
            throttled_check
        );

        // While throttled, more events arrive:
        tx.send(WatcherMessage::Reload(vec![])).unwrap();
        let throttled_check2 =
            tokio::time::timeout(Duration::from_millis(80), render_rx.recv()).await;
        assert!(
            throttled_check2.is_err(),
            "Expected watcher to stay throttled during event storm"
        );

        // After quiet period (> resume_delay_ms = 150ms), one authoritative reload is emitted
        let settle1 = tokio::time::timeout(Duration::from_millis(1000), render_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            settle1,
            RenderCommand::Action(Action::Custom(FsAction::SaveInput))
        ));
        let settle2 = tokio::time::timeout(Duration::from_millis(1000), render_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            settle2,
            RenderCommand::Action(Action::Custom(FsAction::Reload))
        ));
    }

    #[tokio::test]
    async fn test_thrash_prevention_resets_on_path_switch() {
        let (render_tx, mut render_rx) = mpsc::unbounded_channel();
        let config = WatcherConfig {
            fs_poll_ms: Duration::from_millis(100),
            debounce_ms: Duration::from_millis(20),
            max_watched_dirs: 128,
            thrash_threshold: ThrashSetting {
                count: 2,
                duration_ms: Duration::from_millis(1000),
                resume_delay_ms: Duration::from_millis(150),
            },
        };

        let (watcher, tx) = FsWatcher::new(config, render_tx);
        watcher.spawn().unwrap();

        let dir1 = std::env::temp_dir();
        let dir2 = std::env::temp_dir().join("fist_test_dir2");
        let _ = std::fs::create_dir_all(&dir2);

        tx.send(WatcherMessage::Switch(
            vec![dir1.clone()],
            WatchOptions::default(),
        ))
        .unwrap();

        // 1st reload on dir1: emitted
        tx.send(WatcherMessage::Reload(vec![])).unwrap();
        let _ = tokio::time::timeout(Duration::from_millis(100), render_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let _ = tokio::time::timeout(Duration::from_millis(100), render_rx.recv())
            .await
            .unwrap()
            .unwrap();

        // Switch to dir2: should reset storm state
        tx.send(WatcherMessage::Switch(
            vec![dir2.clone()],
            WatchOptions::default(),
        ))
        .unwrap();

        // 1st reload on dir2: should NOT be throttled because count is 1 for dir2
        tx.send(WatcherMessage::Reload(vec![])).unwrap();
        let cmd1 = tokio::time::timeout(Duration::from_millis(100), render_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            cmd1,
            RenderCommand::Action(Action::Custom(FsAction::SaveInput))
        ));
        let cmd2 = tokio::time::timeout(Duration::from_millis(100), render_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            cmd2,
            RenderCommand::Action(Action::Custom(FsAction::Reload))
        ));

        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[tokio::test]
    async fn test_must_watch_disables_throttling() {
        let (render_tx, mut render_rx) = mpsc::unbounded_channel();
        let config = WatcherConfig {
            fs_poll_ms: Duration::from_millis(100),
            debounce_ms: Duration::from_millis(20),
            max_watched_dirs: 128,
            thrash_threshold: ThrashSetting {
                count: 2,
                duration_ms: Duration::from_millis(1000),
                resume_delay_ms: Duration::from_millis(150),
            },
        };

        let (watcher, tx) = FsWatcher::new(config, render_tx);
        watcher.spawn().unwrap();

        let temp_dir = std::env::temp_dir();
        tx.send(WatcherMessage::MustWatch(temp_dir.clone()))
            .unwrap();
        tx.send(WatcherMessage::Switch(
            vec![temp_dir.clone()],
            WatchOptions::default(),
        ))
        .unwrap();

        // Send 3 reloads (> count 2)
        for _ in 0..3 {
            tx.send(WatcherMessage::Reload(vec![])).unwrap();
            let _ = tokio::time::timeout(Duration::from_millis(100), render_rx.recv())
                .await
                .unwrap()
                .unwrap();
            let _ = tokio::time::timeout(Duration::from_millis(100), render_rx.recv())
                .await
                .unwrap()
                .unwrap();
            tx.send(WatcherMessage::Switch(
                vec![temp_dir.clone()],
                WatchOptions::default(),
            ))
            .unwrap();
        }
    }

    /// Hidden and `.gitignore`d event paths stop at the worker; a normal path
    /// reaches the debounce timer.
    ///
    /// The worker is driven directly: the filter is what is under test, and a
    /// live backend would feed its own events into the same channel, leaving
    /// the negative assertions at the mercy of the platform's event latency.
    #[test]
    fn test_watcher_filters_hidden_and_ignored_paths() {
        let (render_tx, _render_rx) = mpsc::unbounded_channel();
        let (fs_watcher, _path_tx) = FsWatcher::new(WatcherConfig::default(), render_tx);
        let (timer_tx, mut timer_rx) = mpsc::unbounded_channel();
        let watcher = fs_watcher.start_watcher().unwrap();
        let mut worker = WatcherWorker {
            path_rx: fs_watcher.path_rx,
            timer_tx,
            watcher,
            current_paths: Vec::new(),
            must_watch: None,
            current_options: None,
            current_gitignores: Vec::new(),
            is_paused: true,
            pending: None,
            max_watched_dirs: WatcherConfig::default().max_watched_dirs,
        };

        let root = std::env::temp_dir().join("fist_test_watcher_filter");
        let other = std::env::temp_dir().join("fist_test_watcher_filter_other");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(root.join(".gitignore"), "target/\n*.tmp\n").unwrap();
        std::fs::write(other.join(".gitignore"), "ignored/\n*.log\n").unwrap();
        // the worker registers, and filters against, the canonical roots
        let root = watch_root(root);
        let other = watch_root(other);

        assert!(worker.handle_message(WatcherMessage::Switch(
            vec![root.clone(), other.clone()],
            WatchOptions {
                ignore: true,
                recursive: true,
                ..Default::default()
            },
        )));
        assert!(matches!(
            timer_rx.try_recv(),
            Ok(TimerMessage::Switched { reset: true, .. })
        ));

        for filtered in [
            root.join(".git").join("index.lock"),
            root.join("target").join("debug").join("app"),
            root.join("scratch.tmp"),
            other.join("ignored").join("x"),
            other.join("scratch.log"),
        ] {
            assert!(
                worker.handle_message(WatcherMessage::Reload(vec![filtered.clone()])),
                "worker stopped on {filtered:?}"
            );
            assert!(
                timer_rx.try_recv().is_err(),
                "expected {filtered:?} to be filtered"
            );
        }

        for allowed in [
            root.join("src").join("main.rs"),
            other.join("src").join("main.rs"),
        ] {
            assert!(worker.handle_message(WatcherMessage::Reload(vec![allowed])));
            assert!(matches!(timer_rx.try_recv(), Ok(TimerMessage::Reload)));
        }

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn test_watcher_limits_watched_directories() {
        let (render_tx, _render_rx) = mpsc::unbounded_channel();
        let (fs_watcher, _path_tx) = FsWatcher::new(
            WatcherConfig {
                max_watched_dirs: 2,
                ..Default::default()
            },
            render_tx,
        );
        let (timer_tx, mut timer_rx) = mpsc::unbounded_channel();
        let watcher = fs_watcher.start_watcher().unwrap();
        let mut worker = WatcherWorker {
            path_rx: fs_watcher.path_rx,
            timer_tx,
            watcher,
            current_paths: Vec::new(),
            must_watch: None,
            current_options: None,
            current_gitignores: Vec::new(),
            is_paused: true,
            pending: None,
            max_watched_dirs: 2,
        };

        assert!(worker.handle_message(WatcherMessage::Switch(
            vec![
                PathBuf::from("/tmp/fist_limit_c"),
                PathBuf::from("/tmp/fist_limit_a"),
                PathBuf::from("/tmp/fist_limit_b"),
            ],
            WatchOptions::default(),
        )));
        assert!(matches!(
            timer_rx.try_recv(),
            Ok(TimerMessage::Switched { reset: true, .. })
        ));
        assert_eq!(
            worker.current_paths,
            [
                PathBuf::from("/tmp/fist_limit_a"),
                PathBuf::from("/tmp/fist_limit_b"),
            ]
        );
    }

    #[test]
    fn test_coalesce_consecutive_switches_and_pause() {
        let (render_tx, _render_rx) = mpsc::unbounded_channel();
        let (fs_watcher, path_tx) = FsWatcher::new(WatcherConfig::default(), render_tx);
        let (timer_tx, _timer_rx) = mpsc::unbounded_channel();
        let watcher = fs_watcher.start_watcher().unwrap();

        let mut worker = WatcherWorker {
            path_rx: fs_watcher.path_rx,
            timer_tx,
            watcher,
            current_paths: Vec::new(),
            must_watch: None,
            current_options: None,
            current_gitignores: Vec::new(),
            is_paused: true,
            pending: None,
            max_watched_dirs: WatcherConfig::default().max_watched_dirs,
        };

        path_tx
            .send(WatcherMessage::Switch(
                vec![PathBuf::from("/tmp/a")],
                WatchOptions::default(),
            ))
            .unwrap();
        path_tx
            .send(WatcherMessage::Switch(
                vec![PathBuf::from("/tmp/b")],
                WatchOptions::default(),
            ))
            .unwrap();
        path_tx
            .send(WatcherMessage::Reload(vec![PathBuf::from("/tmp/b/f")]))
            .unwrap();

        assert!(matches!(
            worker.next_message(),
            Some(WatcherMessage::Switch(p, _)) if p == vec![PathBuf::from("/tmp/b")]
        ));
        assert!(matches!(
            worker.next_message(),
            Some(WatcherMessage::Reload(_))
        ));

        path_tx
            .send(WatcherMessage::Switch(
                vec![PathBuf::from("/tmp/c")],
                WatchOptions::default(),
            ))
            .unwrap();
        path_tx.send(WatcherMessage::Pause).unwrap();
        assert!(matches!(worker.next_message(), Some(WatcherMessage::Pause)));
    }
}
