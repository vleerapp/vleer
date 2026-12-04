use anyhow::{Context, Result};
use futures::StreamExt;
use futures::channel::mpsc;
use futures::lock::Mutex as AsyncMutex;
use gpui::{App, BackgroundExecutor, Global};
use notify::{EventKind, RecursiveMode};
use notify_debouncer_full::{DebounceEventResult, Debouncer, RecommendedCache, new_debouncer};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use std::time::{Instant, UNIX_EPOCH};
use tracing::{debug, error, info, warn};

use crate::data::config::Config;
use crate::data::db::{BatchTrack, Database, ScanCache};
use crate::data::jobs::Jobs;
use crate::data::metadata::{AudioMetadata, read_audio_format, read_track};
use crate::data::models::AudioFormat;
use crate::data::telemetry::Telemetry;
use crate::ui::components::context_menu::{BackgroundUiEvent, BackgroundUiNotifier};
use crate::ui::layout::navbar;

type FsWatcher = Debouncer<notify::RecommendedWatcher, RecommendedCache>;

const SUPPORTED_EXTENSIONS: &[&str] = &[
    "aac", "aiff", "aif", "flac", "mp3", "mp4", "m4a", "mp4a", "ogg", "oga", "opus", "wav", "wv",
];

const DB_FLUSH_SIZE: usize = 4096;
const FORMAT_BACKFILL_CHUNK: usize = 512;
const FLUSH_INTERVAL: Duration = Duration::from_secs(1);
const UI_REFRESH_INTERVAL: Duration = Duration::from_millis(500);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone)]
pub struct ScanStats {
    pub scanned: usize,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub missing: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum ScanPhase {
    #[default]
    Idle,
    Scanning,
    Completed,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScanProgress {
    pub current: usize,
    pub total: usize,
    pub phase: ScanPhase,
}

#[derive(Debug, Clone)]
pub struct ScannedTrack {
    pub path: PathBuf,
    pub file_size: i64,
    pub file_modified: i64,
    pub metadata: AudioMetadata,
    pub audio_hash: String,
    pub recheck_image: bool,
}

type ReadOutcome = Option<(Option<ScannedTrack>, bool)>;

#[derive(Default)]
struct ScanOptions {
    force: bool,
}

#[derive(Clone)]
pub struct Scanner {
    scan_paths: Arc<std::sync::RwLock<Vec<PathBuf>>>,
    watcher: Arc<std::sync::Mutex<Option<FsWatcher>>>,
    scan_lock: Arc<AsyncMutex<()>>,
    cancel_flag: Arc<AtomicBool>,
    scan_generation: Arc<AtomicU64>,
    force_pending: Arc<AtomicBool>,
    format_backfill_running: Arc<AtomicBool>,
    pending_changed_paths: Arc<AsyncMutex<HashSet<PathBuf>>>,
    incremental_worker_running: Arc<AtomicBool>,

    jobs: Jobs,
    executor: BackgroundExecutor,
    background_ui: Option<BackgroundUiNotifier>,
}

impl Global for Scanner {}

impl Scanner {
    pub fn new(
        scan_paths: Vec<PathBuf>,
        executor: BackgroundExecutor,
        background_ui: Option<BackgroundUiNotifier>,
    ) -> Self {
        Self {
            scan_paths: Arc::new(std::sync::RwLock::new(scan_paths)),
            watcher: Arc::new(std::sync::Mutex::new(None)),
            scan_lock: Arc::new(AsyncMutex::new(())),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            scan_generation: Arc::new(AtomicU64::new(0)),
            force_pending: Arc::new(AtomicBool::new(false)),
            format_backfill_running: Arc::new(AtomicBool::new(false)),
            pending_changed_paths: Arc::new(AsyncMutex::new(HashSet::new())),
            incremental_worker_running: Arc::new(AtomicBool::new(false)),
            jobs: Jobs::new(executor.clone(), background_ui.clone()),
            executor,
            background_ui,
        }
    }

    fn get_scan_paths(&self) -> Vec<PathBuf> {
        self.scan_paths
            .read()
            .map(|p| p.clone())
            .unwrap_or_default()
    }

    fn install_watcher(&self, watcher: FsWatcher) {
        if let Ok(mut slot) = self.watcher.lock() {
            *slot = Some(watcher);
        }
    }

    pub fn update_scan_paths(&self, new_paths: Vec<PathBuf>) {
        let old_paths: Vec<PathBuf> = {
            let mut paths = match self.scan_paths.write() {
                Ok(p) => p,
                Err(_) => return,
            };
            let old = paths.clone();
            *paths = new_paths.clone();
            old
        };

        if old_paths == new_paths {
            return;
        }

        let watcher = self.watcher.clone();
        self.executor
            .spawn(async move {
                if let Ok(mut watcher_slot) = watcher.lock()
                    && let Some(watcher) = watcher_slot.as_mut()
                {
                    for old in &old_paths {
                        if !new_paths.contains(old)
                            && let Err(e) = watcher.unwatch(old)
                        {
                            warn!("Failed to unwatch {:?}: {}", old, e);
                        }
                    }
                    for new_p in &new_paths {
                        if !old_paths.contains(new_p)
                            && new_p.exists()
                            && let Err(e) = watcher.watch(new_p, RecursiveMode::Recursive)
                        {
                            warn!("Failed to watch {:?}: {}", new_p, e);
                        }
                    }
                }
            })
            .detach();
    }

    fn request_cancel(&self) {
        self.cancel_flag.store(true, Ordering::Release);
    }

    pub async fn relocate_path_exclusive(
        &self,
        db: &Database,
        old: &str,
        new: &str,
    ) -> Result<usize> {
        self.request_cancel();
        let _scan_guard = self.scan_lock.lock().await;
        let moved = db.rebase_songs_dir(old, new)?;
        rebase_missing(old, new);
        Ok(moved)
    }

    pub async fn delete_files_exclusive(&self, db: &Database, paths: &[String]) -> Result<usize> {
        let _scan_guard = self.scan_lock.lock().await;
        db.delete_local_files(paths)
    }

    pub async fn delete_path_exclusive(&self, db: &Database, dir: &str) -> Result<usize> {
        self.request_cancel();
        let _scan_guard = self.scan_lock.lock().await;
        db.delete_songs_in_dir(dir)
    }

    fn is_cancelled(&self) -> bool {
        self.cancel_flag.load(Ordering::Acquire)
    }

    fn update_scan_progress(&self, progress: ScanProgress) {
        use crate::status::StatusColor;
        let reporter = navbar::status();
        match progress.phase {
            ScanPhase::Idle => reporter.clear("library.scan"),
            ScanPhase::Completed => reporter.set(
                "library.scan",
                "Scanning: done",
                Some(1.0),
                StatusColor::Accent,
            ),
            ScanPhase::Scanning => {
                if progress.total == 0 {
                    reporter.clear("library.scan");
                } else {
                    let ratio = (progress.current as f32 / progress.total as f32).clamp(0.0, 1.0);
                    reporter.set(
                        "library.scan",
                        format!(
                            "Scanning: {}/{} - {:.0}%",
                            progress.current,
                            progress.total,
                            ratio * 100.0
                        ),
                        Some(ratio),
                        StatusColor::Accent,
                    );
                }
            }
        }
    }

    fn clear_scan_progress(&self) {
        self.update_scan_progress(ScanProgress::default());
    }

    pub fn init(cx: &mut App) {
        let config = cx.global::<Config>().clone();
        let db = cx.global::<Database>().clone();
        let telemetry = cx.global::<Telemetry>().clone();
        let background_ui = cx.try_global::<BackgroundUiNotifier>().cloned();
        let executor = cx.background_executor().clone();

        let scan_paths = expand_scan_paths(&config.get().library.paths);
        let scanner = Scanner::new(scan_paths, executor.clone(), background_ui.clone());

        cx.set_global(scanner.clone());

        let scanner = Arc::new(scanner);
        let db_arc = Arc::new(db.clone());

        let scanner_for_observe = scanner.clone();
        let db_for_observe = db.clone();
        let background_ui_for_observe = background_ui.clone();
        let last_paths: Arc<std::sync::Mutex<Vec<PathBuf>>> =
            Arc::new(std::sync::Mutex::new(scanner.get_scan_paths()));
        cx.observe_global::<Config>(move |cx| {
            let new_paths = expand_scan_paths(&cx.global::<Config>().get().library.paths);
            let (changed, removed_paths) = {
                let mut last = match last_paths.lock() {
                    Ok(l) => l,
                    Err(_) => return,
                };
                if *last == new_paths {
                    (false, Vec::new())
                } else {
                    let removed: Vec<PathBuf> = last
                        .iter()
                        .filter(|p| !new_paths.contains(p))
                        .cloned()
                        .collect();
                    *last = new_paths.clone();
                    (true, removed)
                }
            };
            if !changed {
                return;
            }

            info!("Scan paths changed, updating watcher and rescanning");
            scanner_for_observe.update_scan_paths(new_paths);

            let scanner_clone = scanner_for_observe.clone();
            let db_clone = db_for_observe.clone();
            let background_ui_clone = background_ui_for_observe.clone();
            cx.background_executor()
                .spawn(async move {
                    let observer_start = std::time::Instant::now();
                    if !removed_paths.is_empty() {
                        warn!(
                            "{} scan path(s) removed from config — songs under them were kept in the library. Remove them manually in Settings if no longer needed: {:?}",
                            removed_paths.len(),
                            removed_paths
                        );
                    }

                    let scan_start = std::time::Instant::now();
                    match scanner_clone.scan(&db_clone).await {
                        Ok(stats) => {
                            info!(
                                "Path-change rescan in {:?} (observer total {:?}) - Scanned: {}, Added: {}, Updated: {}, Missing: {}",
                                scan_start.elapsed(),
                                observer_start.elapsed(),
                                stats.scanned, stats.added, stats.updated, stats.missing
                            );
                            if (stats.added > 0 || stats.updated > 0 || stats.removed > 0)
                                && let Some(background_ui) = &background_ui_clone
                            {
                                background_ui.notify(BackgroundUiEvent::LibraryDataChanged);
                            }
                        }
                        Err(e) => {
                            error!("Path-change rescan failed: {}", e);
                        }
                    }
                })
                .detach();
        })
        .detach();

        let exec = executor.clone();
        executor
            .spawn(async move {
                match MusicWatcher::install(scanner.clone(), db_arc, exec.clone()) {
                    Ok(mut rx) => {
                        let db_clone = db.clone();
                        let telemetry_clone = telemetry.clone();
                        let config_clone = config.clone();
                        let background_ui_clone = background_ui.clone();
                        exec.clone()
                            .spawn(async move {
                                while let Some(stats) = rx.next().await {
                                    info!(
                                        "Library scan completed - Scanned: {}, Added: {}, Updated: {}, Missing: {}",
                                        stats.scanned, stats.added, stats.updated, stats.missing
                                    );

                                    if stats.scanned > 0 || stats.removed > 0 {
                                        telemetry_clone.submit(&db_clone, &config_clone);
                                    }

                                    if (stats.added > 0 || stats.updated > 0 || stats.removed > 0)
                                        && let Some(background_ui) = &background_ui_clone
                                    {
                                        background_ui
                                            .notify(BackgroundUiEvent::LibraryDataChanged);
                                    }
                                }
                            })
                            .detach();

                        let db_clone = db.clone();
                        let telemetry_clone = telemetry.clone();
                        let config_clone = config.clone();
                        let background_ui_clone = background_ui.clone();

                        exec.spawn(async move {
                                match scanner.scan(&db_clone).await {
                                Ok(stats) => {

                                    if stats.scanned > 0
                                        || stats.removed > 0
                                        || telemetry_clone.version_changed()
                                    {
                                        telemetry_clone.submit(&db_clone, &config_clone);
                                    }

                                    if (stats.added > 0 || stats.updated > 0 || stats.removed > 0)
                                        && let Some(background_ui) = &background_ui_clone
                                    {
                                        background_ui
                                            .notify(BackgroundUiEvent::LibraryDataChanged);
                                    }
                                }
                                Err(e) => {
                                    error!("Initial scan failed: {}", e);
                                }
                            }
                        })
                        .detach();
                    }
                    Err(e) => {
                        error!("Failed to initialize music watcher: {}", e);
                    }
                }
            })
            .detach();
    }

    fn is_audio_file(path: &Path) -> bool {
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| {
                SUPPORTED_EXTENSIONS
                    .iter()
                    .any(|known| ext.eq_ignore_ascii_case(known))
            })
            .unwrap_or(false)
    }

    fn should_process_file(
        existing_size: i64,
        existing_modified: i64,
        current_size: i64,
        current_modified: i64,
        force: bool,
    ) -> bool {
        force || existing_size != current_size || existing_modified != current_modified
    }

    async fn collect_audio_files(&self) -> Result<Vec<PathBuf>> {
        let mut all_files = Vec::new();
        let scan_paths = self.get_scan_paths();

        for root in scan_paths {
            if self.is_cancelled() {
                break;
            }
            if !root.exists() || !root.is_dir() {
                continue;
            }

            let cancel_flag = self.cancel_flag.clone();
            let files = self
                .executor
                .spawn(async move { walk_dir_fast(&root, &cancel_flag) })
                .await;

            all_files.extend(files);
        }

        let downloads = crate::data::downloads::downloads_dir();
        all_files.retain(|path| !path.starts_with(&downloads));
        Ok(all_files)
    }

    fn collect_song_paths(&self, db: &Database) -> Result<Vec<String>> {
        db.get_song_paths()
    }

    fn collect_existing_track_state(&self, db: &Database) -> Result<HashMap<String, (i64, i64)>> {
        let states = db.get_song_file_states()?;
        Ok(states
            .into_iter()
            .map(|(path, size, modified)| (path, (size, modified)))
            .collect())
    }

    fn find_missing_songs(
        &self,
        db: &Database,
        scanned_files: &HashSet<String>,
    ) -> Result<Vec<String>> {
        let paths = self.collect_song_paths(db)?;
        Ok(paths
            .into_iter()
            .filter(|p| !scanned_files.contains(p))
            .collect())
    }

    fn remove_missing_songs(
        &self,
        db: &Database,
        scanned_files: &HashSet<String>,
    ) -> Result<(usize, usize)> {
        let merged = match db.relink_unhashed_songs() {
            Ok(n) => n,
            Err(e) => {
                warn!("Failed to merge stale songs: {e}");
                0
            }
        };
        if merged > 0 {
            info!("Merged {merged} stale song(s) into their moved copies");
        }

        let mut stale_paths = self.find_missing_songs(db, scanned_files)?;
        let pruned = db.prune_redundant_sources(&stale_paths)?;
        stale_paths.retain(|p| !pruned.contains(p));
        if set_missing(stale_paths.clone())
            && let Some(ui) = &self.background_ui
        {
            ui.notify(BackgroundUiEvent::LibraryDataChanged);
        }

        if !stale_paths.is_empty() {
            warn!(
                "{} songs are missing from disk but were kept in the library. Remove them manually in Settings if no longer needed.",
                stale_paths.len()
            );
            for p in &stale_paths {
                warn!("Missing: {}", p);
            }
        }

        Ok((merged, stale_paths.len()))
    }

    fn start_format_backfill(&self, db: &Database) {
        if self.format_backfill_running.swap(true, Ordering::AcqRel) {
            return;
        }
        let db = db.clone();
        let running = self.format_backfill_running.clone();
        self.executor
            .spawn(async move {
                if let Err(e) = backfill_formats(&db) {
                    warn!("Failed to fill in audio formats: {e}");
                }
                running.store(false, Ordering::Release);
            })
            .detach();
    }

    async fn scan_with_options(&self, db: &Database, options: ScanOptions) -> Result<ScanStats> {
        let mut scanned = 0;
        let mut added = 0;
        let mut updated = 0;
        let mut skipped = 0;
        let mut failed = 0;

        let walk_started = Instant::now();
        let audio_files = self.collect_audio_files().await?;
        let walk_time = walk_started.elapsed();
        if self.is_cancelled() {
            info!("Scan cancelled before processing files");
            self.clear_scan_progress();
            return Ok(ScanStats {
                scanned: 0,
                added: 0,
                updated: 0,
                removed: 0,
                missing: 0,
            });
        }
        let state_started = Instant::now();
        let existing_track_state = Arc::new(self.collect_existing_track_state(db)?);
        let state_time = state_started.elapsed();
        let total_files = audio_files.len();
        let scanned_files: HashSet<String> = audio_files
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();

        self.update_scan_progress(ScanProgress {
            current: 0,
            total: total_files.max(1),
            phase: ScanPhase::Scanning,
        });

        let force = options.force;
        crate::data::db::write_profile::reset();
        let files = Arc::new(audio_files);
        let files_done = Arc::new(AtomicUsize::new(0));

        let (outcome_tx, mut outcome_rx) = futures::channel::mpsc::unbounded::<ReadOutcome>();
        if !files.is_empty() {
            let files = files.clone();
            let state = existing_track_state.clone();
            let files_done = files_done.clone();
            let cancel_flag = self.cancel_flag.clone();
            process_pool().spawn(move || {
                files.par_iter().for_each_with(outcome_tx, |tx, path| {
                    if cancel_flag.load(Ordering::Relaxed) {
                        return;
                    }
                    let outcome = process_one_file(path, &state, force);
                    files_done.fetch_add(1, Ordering::Relaxed);
                    let _ = tx.unbounded_send(outcome);
                });
            });
        }

        let progress_scanner = self.clone();
        let progress_counter = files_done.clone();
        let progress_executor = self.executor.clone();
        let progress_total = total_files.max(1);
        let _progress_ticker = self.executor.spawn(async move {
            loop {
                progress_executor.timer(PROGRESS_INTERVAL).await;
                progress_scanner.update_scan_progress(ScanProgress {
                    current: progress_counter.load(Ordering::Relaxed),
                    total: progress_total,
                    phase: ScanPhase::Scanning,
                });
            }
        });

        let mut read_time = Duration::ZERO;
        let mut write_time = Duration::ZERO;
        let mut cache = ScanCache::default();
        let mut pending: Vec<ScannedTrack> = Vec::with_capacity(DB_FLUSH_SIZE);
        let mut last_ui_refresh = Instant::now();
        let mut dirty = false;
        let mut cancelled = false;

        let mut last_flush = Instant::now();
        let mut finished = files.is_empty();

        while !finished {
            let waiting = Instant::now();
            let next = match outcome_rx.try_recv() {
                Ok(outcome) => Some(outcome),
                Err(futures::channel::mpsc::TryRecvError::Closed) => None,
                Err(futures::channel::mpsc::TryRecvError::Empty) => {
                    let wait = FLUSH_INTERVAL.saturating_sub(last_flush.elapsed());
                    let timer = self.executor.timer(wait);
                    match futures::future::select(outcome_rx.next(), timer).await {
                        futures::future::Either::Left((next, _)) => next,
                        futures::future::Either::Right(_) => {
                            read_time += waiting.elapsed();
                            if !pending.is_empty() {
                                self.flush_pending(
                                    db,
                                    &mut pending,
                                    &mut cache,
                                    &mut write_time,
                                    (&mut scanned, &mut added, &mut updated, &mut failed),
                                );
                                dirty = true;
                                last_flush = Instant::now();
                            }
                            if self.is_cancelled() {
                                cancelled = true;
                                break;
                            }
                            continue;
                        }
                    }
                }
            };
            read_time += waiting.elapsed();

            match next {
                Some(Some((_, true))) => failed += 1,
                Some(Some((Some(track), _))) => pending.push(track),
                Some(Some((None, _)) | None) => skipped += 1,
                None => finished = true,
            }

            if self.is_cancelled() {
                cancelled = true;
                while let Ok(outcome) = outcome_rx.try_recv() {
                    match outcome {
                        Some((_, true)) => failed += 1,
                        Some((Some(track), _)) => pending.push(track),
                        _ => {}
                    }
                }
                break;
            }

            if !pending.is_empty()
                && (pending.len() >= DB_FLUSH_SIZE
                    || last_flush.elapsed() >= FLUSH_INTERVAL
                    || finished)
            {
                self.flush_pending(
                    db,
                    &mut pending,
                    &mut cache,
                    &mut write_time,
                    (&mut scanned, &mut added, &mut updated, &mut failed),
                );
                dirty = true;
                last_flush = Instant::now();
            }

            if dirty
                && last_ui_refresh.elapsed() >= UI_REFRESH_INTERVAL
                && let Some(ref ui) = self.background_ui
            {
                ui.notify(BackgroundUiEvent::LibraryDataChanged);
                last_ui_refresh = Instant::now();
                dirty = false;
            }
        }

        if !pending.is_empty() {
            let flush_started = Instant::now();
            match self.flush_batch(db, &pending, &mut cache) {
                Ok((batch_added, batch_updated)) => {
                    scanned += pending.len();
                    added += batch_added;
                    updated += batch_updated;
                }
                Err(e) => {
                    error!("Failed to write final scan batch: {}", e);
                    failed += pending.len();
                }
            }
            write_time += flush_started.elapsed();
            pending.clear();
        }

        let index_started = Instant::now();
        if added > 0 || updated > 0 {
            db.rebuild_search_index();
        }
        let index_time = index_started.elapsed();

        if cancelled || self.is_cancelled() {
            info!(
                "Scan cancelled mid-progress: {} scanned, {} added, {} updated, {} skipped, {} failed",
                scanned, added, updated, skipped, failed
            );
            self.clear_scan_progress();
            return Ok(ScanStats {
                scanned,
                added,
                updated,
                removed: 0,
                missing: 0,
            });
        }

        let missing_started = Instant::now();
        let (merged, missing) = self.remove_missing_songs(db, &scanned_files)?;
        let missing_time = missing_started.elapsed();
        if let Err(e) = db.merge_local_with_server_copies() {
            warn!("Failed to merge server copies: {e}");
        }
        self.start_format_backfill(db);

        info!(
            "Scan complete: {} scanned, {} added, {} updated, {} skipped, {} failed, {} missing",
            scanned, added, updated, skipped, failed, missing
        );
        info!(
            "Scan phases: walk {:?}, existing state {:?}, read {:?}, write {:?}, search index {:?}, missing {:?}",
            walk_time, state_time, read_time, write_time, index_time, missing_time
        );
        let (lock, albums, songs, artists, genres, commit) =
            crate::data::db::write_profile::snapshot();
        let (commits, wal_mb) = crate::data::db::write_profile::commit_stats();
        info!(
            "Write breakdown: waiting for connection {lock:?}, albums {albums:?}, songs \
             {songs:?}, artists {artists:?}, genres {genres:?}, commit {commit:?} over \
             {commits} transactions, wal {wal_mb}MB"
        );

        self.update_scan_progress(ScanProgress {
            current: total_files.max(1),
            total: total_files.max(1),
            phase: ScanPhase::Completed,
        });
        self.clear_scan_progress();

        if (added > 0 || updated > 0 || merged > 0)
            && let Some(ui) = &self.background_ui
        {
            ui.notify(BackgroundUiEvent::LibraryDataChanged);
        }

        Ok(ScanStats {
            scanned,
            added,
            updated,
            removed: merged,
            missing,
        })
    }

    async fn run_scan(&self, db: &Database, options: ScanOptions) -> Result<ScanStats> {
        if options.force {
            self.force_pending.store(true, Ordering::Release);
        }
        let my_gen = self
            .scan_generation
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        self.request_cancel();

        let _scan_guard = self.scan_lock.lock().await;

        if self.scan_generation.load(Ordering::Acquire) != my_gen {
            debug!("Scan request {} superseded before start", my_gen);
            return Ok(ScanStats {
                scanned: 0,
                added: 0,
                updated: 0,
                removed: 0,
                missing: 0,
            });
        }

        self.jobs.cancel();

        self.cancel_flag.store(false, Ordering::Release);
        let options = ScanOptions {
            force: self.force_pending.load(Ordering::Acquire),
        };
        let result = self.scan_with_options(db, options).await;
        if result.is_ok() && !self.is_cancelled() {
            self.force_pending.store(false, Ordering::Release);
        }
        if result.is_err() {
            self.clear_scan_progress();
        }
        if result.is_ok() && !self.is_cancelled() {
            self.jobs.start(db, false);
        }
        result
    }

    pub fn refetch_metadata(&self, db: &Database) {
        self.jobs.start(db, true);
    }

    pub async fn scan(&self, db: &Database) -> Result<ScanStats> {
        self.run_scan(db, ScanOptions::default()).await
    }

    pub async fn force_scan(&self, db: &Database) -> Result<ScanStats> {
        self.run_scan(db, ScanOptions { force: true }).await
    }

    fn reconcile_missing(&self, db: &Database, touched: &[PathBuf]) -> bool {
        let mut back = HashSet::new();
        let mut gone = Vec::new();
        for path in touched {
            let key = path.to_string_lossy().into_owned();
            if path.exists() {
                back.insert(key);
            } else if db.get_local_file_state(&key).ok().flatten().is_some() {
                gone.push(key);
            } else if !Self::is_audio_file(path) {
                gone.extend(
                    db.get_library_files_in_dir(&key)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|f| f.file_path)
                        .filter(|p| !Path::new(p).exists()),
                );
            }
        }
        match db.prune_redundant_sources(&gone) {
            Ok(pruned) => gone.retain(|p| !pruned.contains(p)),
            Err(e) => warn!("Failed to prune replaced files: {e}"),
        }
        update_missing(&back, gone)
    }

    fn process_changed_files_inner(
        &self,
        db: &Database,
        changed_paths: Vec<PathBuf>,
    ) -> Result<ScanStats> {
        let mut cache = ScanCache::default();
        let mut pending: Vec<ScannedTrack> = Vec::new();
        let touched: Vec<PathBuf> = changed_paths.clone();

        for path in changed_paths {
            if !path.is_file()
                || !Self::is_audio_file(&path)
                || path.starts_with(crate::data::downloads::downloads_dir())
            {
                continue;
            }

            let file_meta = match std::fs::metadata(&path) {
                Ok(m) => m,
                Err(e) => {
                    warn!("Failed to read file metadata from {:?}: {}", path, e);
                    continue;
                }
            };

            let file_size = file_meta.len() as i64;
            let file_modified = file_meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);

            let existing = db
                .get_local_file_state(path.to_string_lossy().as_ref())
                .ok()
                .flatten();

            if existing == Some((file_size, file_modified)) {
                continue;
            }

            let (metadata, audio_hash) = match read_track(&path) {
                Ok(track) => track,
                Err(e) => {
                    warn!("Failed to read metadata from {:?}: {}", path, e);
                    continue;
                }
            };

            pending.push(ScannedTrack {
                path,
                file_size,
                file_modified,
                metadata,
                audio_hash,
                recheck_image: true,
            });
        }

        let (added, updated) = self.flush_batch(db, &pending, &mut cache)?;
        if added > 0 || updated > 0 {
            if let Err(e) = db.merge_local_with_server_copies() {
                warn!("Failed to merge server copies: {e}");
            }
            db.rebuild_search_index();
        }

        if self.reconcile_missing(db, &touched)
            && let Some(ui) = &self.background_ui
        {
            ui.notify(BackgroundUiEvent::LibraryDataChanged);
        }

        Ok(ScanStats {
            scanned: pending.len(),
            added,
            updated,
            removed: 0,
            missing: 0,
        })
    }

    pub async fn queue_changed_files(
        &self,
        db: Arc<Database>,
        tx: mpsc::UnboundedSender<ScanStats>,
        changed_paths: Vec<PathBuf>,
    ) {
        if changed_paths.is_empty() {
            return;
        }

        {
            let mut pending = self.pending_changed_paths.lock().await;
            pending.extend(changed_paths);
        }

        if self.incremental_worker_running.swap(true, Ordering::AcqRel) {
            return;
        }

        let scanner = self.clone();
        self.executor
            .spawn(async move {
                loop {
                    let batch: Vec<PathBuf> = {
                        let mut pending = scanner.pending_changed_paths.lock().await;
                        if pending.is_empty() {
                            Vec::new()
                        } else {
                            pending.drain().collect()
                        }
                    };

                    if batch.is_empty() {
                        scanner
                            .incremental_worker_running
                            .store(false, Ordering::Release);

                        let has_pending = {
                            let pending = scanner.pending_changed_paths.lock().await;
                            !pending.is_empty()
                        };

                        if has_pending
                            && !scanner
                                .incremental_worker_running
                                .swap(true, Ordering::AcqRel)
                        {
                            continue;
                        }

                        break;
                    }

                    info!(
                        "Processing coalesced incremental batch with {} files",
                        batch.len()
                    );

                    let _scan_guard = scanner.scan_lock.lock().await;
                    match scanner.process_changed_files_inner(&db, batch) {
                        Ok(stats) => {
                            info!(
                                "Incremental scan complete - Scanned: {}, Added: {}, Updated: {}, Missing: {}",
                                stats.scanned, stats.added, stats.updated, stats.missing
                            );
                            let _ = tx.unbounded_send(stats);
                        }
                        Err(e) => {
                            error!("Incremental scan failed: {}", e);
                        }
                    }
                }
            })
            .detach();
    }

    fn flush_pending(
        &self,
        db: &Database,
        pending: &mut Vec<ScannedTrack>,
        cache: &mut ScanCache,
        write_time: &mut Duration,
        (scanned, added, updated, failed): (&mut usize, &mut usize, &mut usize, &mut usize),
    ) {
        let started = Instant::now();
        match self.flush_batch(db, pending, cache) {
            Ok((batch_added, batch_updated)) => {
                *scanned += pending.len();
                *added += batch_added;
                *updated += batch_updated;
            }
            Err(e) => {
                error!("Failed to write scan batch: {}", e);
                *failed += pending.len();
            }
        }
        *write_time += started.elapsed();
        pending.clear();
    }

    fn flush_batch(
        &self,
        db: &Database,
        tracks: &[ScannedTrack],
        cache: &mut ScanCache,
    ) -> Result<(usize, usize)> {
        if tracks.is_empty() {
            return Ok((0, 0));
        }

        let paths: Vec<String> = tracks
            .iter()
            .map(|track| track.path.to_string_lossy().into_owned())
            .collect();
        let artists: Vec<Vec<&str>> = tracks
            .iter()
            .map(|track| track.metadata.artists.iter().map(|s| s.as_str()).collect())
            .collect();
        let genres: Vec<Vec<&str>> = tracks
            .iter()
            .map(|track| track.metadata.genres.iter().map(|s| s.as_str()).collect())
            .collect();

        let batch: Vec<BatchTrack<'_>> = tracks
            .iter()
            .enumerate()
            .map(|(i, track)| {
                let meta = &track.metadata;
                BatchTrack {
                    title: meta.title.as_deref().unwrap_or("Unknown"),
                    artists: &artists[i],
                    genres: &genres[i],
                    album: meta.album.as_deref(),
                    album_artist: meta.album_artist.as_deref(),
                    file_path: &paths[i],
                    audio_hash: &track.audio_hash,
                    format: meta.format.map(|format| format.codec),
                    bitrate: meta.format.and_then(|format| format.bitrate),
                    duration: meta.duration.as_millis() as i32,
                    track_number: meta.track_number.map(|n| n as i32),
                    year: meta.year,
                    recheck_image: track.recheck_image,
                    file_size: track.file_size,
                    file_modified: track.file_modified,
                    lufs: meta.lufs,
                    isrc: meta.isrc.as_deref(),
                    disc_number: meta.disc_number.map(|n| n as i32),
                    mbid: meta.mbid.as_deref(),
                    upc: meta.upc.as_deref(),
                    omm_song_id: meta.omm_song_id.as_deref(),
                    omm_album_id: meta.omm_album_id.as_deref(),
                    omm_artist_id: meta.omm_artist_id.as_deref(),
                }
            })
            .collect();

        let added = db.upsert_tracks(&batch, cache)?;
        Ok((added, tracks.len() - added))
    }
}

fn walk_dir_fast(root: &Path, cancel_flag: &AtomicBool) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending_dirs = vec![root.to_path_buf()];
    let mut pool = None;

    while let Some(dir) = pending_dirs.pop() {
        if cancel_flag.load(Ordering::Acquire) {
            break;
        }

        let entries: Vec<std::fs::DirEntry> = match std::fs::read_dir(&dir) {
            Ok(read_dir) => read_dir.filter_map(|e| e.ok()).collect(),
            Err(_) => continue,
        };

        let mut maybe_dirs = Vec::new();
        for entry in entries {
            let path = entry.path();
            let is_file = match entry.file_type() {
                Ok(file_type) if file_type.is_symlink() => path.is_file(),
                Ok(file_type) => file_type.is_file(),
                Err(_) => path.is_file(),
            };
            if is_file && Scanner::is_audio_file(&path) {
                files.push(path);
            } else {
                maybe_dirs.push(path);
            }
        }

        if maybe_dirs.is_empty() {
            continue;
        }

        let subdirs: Vec<PathBuf> = pool.get_or_insert_with(process_pool).install(|| {
            maybe_dirs
                .into_par_iter()
                .filter(|path| {
                    std::fs::symlink_metadata(path)
                        .map(|m| m.is_dir())
                        .unwrap_or(false)
                })
                .collect()
        });
        pending_dirs.extend(subdirs);
    }

    files
}

fn process_pool() -> Arc<rayon::ThreadPool> {
    static POOL: Mutex<Weak<rayon::ThreadPool>> = Mutex::new(Weak::new());
    let mut slot = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pool) = slot.upgrade() {
        return pool;
    }
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(8);
    let pool = Arc::new(
        rayon::ThreadPoolBuilder::new()
            .num_threads(cores * 2)
            .thread_name(|i| format!("scan-io-{i}"))
            .build()
            .expect("failed to build scan IO thread pool"),
    );
    *slot = Arc::downgrade(&pool);
    pool
}

fn backfill_formats(db: &Database) -> Result<()> {
    let paths = db.get_sources_missing_format()?;
    for chunk in paths.chunks(FORMAT_BACKFILL_CHUNK) {
        let formats: Vec<_> = process_pool().install(|| {
            chunk
                .par_iter()
                .filter(|path| Path::new(path).is_file())
                .map(|path| {
                    let format = read_audio_format(Path::new(path)).unwrap_or_else(|e| {
                        debug!("No audio format for {path}: {e}");
                        AudioFormat {
                            codec: "unknown",
                            bitrate: None,
                        }
                    });
                    (path.clone(), format)
                })
                .collect()
        });
        db.store_source_formats(&formats)?;
    }
    Ok(())
}

fn process_one_file(
    path: &Path,
    existing_track_state: &HashMap<String, (i64, i64)>,
    force: bool,
) -> Option<(Option<ScannedTrack>, bool)> {
    let file_meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) => {
            warn!("Failed to read metadata for {:?}: {}", path, e);
            return Some((None, true));
        }
    };

    let file_size = file_meta.len() as i64;
    let file_modified = file_meta
        .modified()
        .ok()
        .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let existing = existing_track_state
        .get(path.to_string_lossy().as_ref())
        .copied();

    let identity_changed = match existing {
        Some((existing_size, existing_modified)) => {
            existing_size != file_size || existing_modified != file_modified
        }
        None => true,
    };

    if let Some((existing_size, existing_modified)) = existing
        && !Scanner::should_process_file(
            existing_size,
            existing_modified,
            file_size,
            file_modified,
            force,
        )
    {
        return Some((None, false));
    }

    let (metadata, audio_hash) = match read_track(path) {
        Ok(track) => track,
        Err(e) => {
            warn!("Failed to read metadata for {:?}: {}", path, e);
            return Some((None, true));
        }
    };

    Some((
        Some(ScannedTrack {
            path: path.to_path_buf(),
            file_size,
            file_modified,
            metadata,
            audio_hash,
            recheck_image: identity_changed,
        }),
        false,
    ))
}

static MISSING: parking_lot::RwLock<Vec<String>> = parking_lot::RwLock::new(Vec::new());

pub fn missing_paths() -> Vec<String> {
    MISSING.read().clone()
}

pub fn path_is_under(path: &str, root: &str) -> bool {
    let root = root.trim_end_matches(std::path::MAIN_SEPARATOR);
    path == root
        || path
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with(std::path::MAIN_SEPARATOR))
}

pub fn missing_count_in(root: &str) -> usize {
    let root = expand_tilde(root).to_string_lossy().into_owned();
    MISSING
        .read()
        .iter()
        .filter(|p| path_is_under(p, &root))
        .count()
}

fn publish_missing(count: usize) {
    if count > 0 {
        navbar::status().set_settings_link(
            "scanner.missing",
            format!(
                "{count} song{} missing from disk",
                if count == 1 { "" } else { "s" }
            ),
            crate::status::StatusColor::Warning,
        );
    } else {
        navbar::status().clear("scanner.missing");
    }
}

fn set_missing(mut paths: Vec<String>) -> bool {
    paths.sort_unstable();
    publish_missing(paths.len());
    let mut missing = MISSING.write();
    let mut previous = std::mem::replace(&mut *missing, paths);
    previous.sort_unstable();
    previous != *missing
}

pub fn forget_missing(removed: &HashSet<String>) {
    let mut missing = MISSING.write();
    missing.retain(|p| !removed.contains(p));
    publish_missing(missing.len());
}

fn update_missing(back: &HashSet<String>, gone: Vec<String>) -> bool {
    let mut missing = MISSING.write();
    let before = missing.len();
    missing.retain(|p| !back.contains(p));
    let known: HashSet<String> = missing.iter().cloned().collect();
    missing.extend(gone.into_iter().filter(|p| !known.contains(p)));
    let changed = missing.len() != before;
    if changed {
        publish_missing(missing.len());
    }
    changed
}

fn rebase_missing(old: &str, new: &str) {
    let old = old.trim_end_matches(std::path::MAIN_SEPARATOR);
    let new = new.trim_end_matches(std::path::MAIN_SEPARATOR);
    for path in MISSING.write().iter_mut() {
        if path_is_under(path, old) {
            *path = format!("{new}{}", &path[old.len()..]);
        }
    }
}

pub fn expand_tilde(path: &str) -> PathBuf {
    if let Some(stripped) = path.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(stripped);
    }
    PathBuf::from(path)
}

pub fn expand_scan_paths(paths: &[String]) -> Vec<PathBuf> {
    paths.iter().map(|p| expand_tilde(p)).collect()
}

pub struct MusicWatcher;

impl MusicWatcher {
    pub fn install(
        scanner: Arc<Scanner>,
        db: Arc<Database>,
        executor: BackgroundExecutor,
    ) -> Result<mpsc::UnboundedReceiver<ScanStats>> {
        let (tx, rx) = mpsc::unbounded::<ScanStats>();
        let scanner_clone = scanner.clone();
        let db_clone = db.clone();
        let exec_clone = executor.clone();

        let mut debouncer = new_debouncer(
            Duration::from_secs(2),
            None,
            move |result: DebounceEventResult| match result {
                Ok(events) => {
                    let mut changed_audio_files: Vec<PathBuf> = Vec::new();
                    let mut removed_files: Vec<PathBuf> = Vec::new();
                    let mut removed_dirs: Vec<String> = Vec::new();

                    for event in events {
                        debug!("File event: {:?} - {:?}", event.kind, event.paths);

                        if matches!(
                            event.kind,
                            EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
                        ) {
                            for path in &event.paths {
                                if path.exists() {
                                    if Scanner::is_audio_file(path) {
                                        changed_audio_files.push(path.clone());
                                    }
                                } else if Scanner::is_audio_file(path) {
                                    removed_files.push(path.clone());
                                } else {
                                    removed_dirs.push(path.to_string_lossy().to_string());
                                }
                            }
                        }
                    }

                    let removed_files: Vec<PathBuf> = removed_files
                        .into_iter()
                        .collect::<HashSet<_>>()
                        .into_iter()
                        .collect();

                    for path in &removed_files {
                        warn!(
                            "File removed from disk, keeping in library: {}",
                            path.to_string_lossy()
                        );
                    }

                    let changed_audio_files: Vec<PathBuf> = changed_audio_files
                        .into_iter()
                        .chain(removed_files)
                        .chain(removed_dirs.into_iter().map(PathBuf::from))
                        .collect::<HashSet<_>>()
                        .into_iter()
                        .collect();

                    if !changed_audio_files.is_empty() {
                        info!(
                            "Detected {} changed audio files, processing incrementally",
                            changed_audio_files.len()
                        );
                        let scanner = scanner_clone.clone();
                        let db = db_clone.clone();
                        let tx = tx.clone();
                        exec_clone
                            .spawn(async move {
                                scanner
                                    .queue_changed_files(db, tx, changed_audio_files)
                                    .await;
                            })
                            .detach();
                    }
                }
                Err(errors) => {
                    for error in errors {
                        error!("Filesystem watch error: {:?}", error);
                    }
                }
            },
        )
        .context("Failed to create filesystem watcher")?;

        for path in scanner.get_scan_paths() {
            if !path.exists() {
                debug!("Skipping non-existent watch path: {:?}", path);
                continue;
            }
            debug!("Watching directory for changes: {:?}", path);
            debouncer
                .watch(&path, RecursiveMode::Recursive)
                .with_context(|| format!("Failed to watch directory: {:?}", path))?;
        }

        scanner.install_watcher(debouncer);

        let sync_paths = scanner.get_scan_paths();
        if let Ok(mut watcher_slot) = scanner.watcher.lock()
            && let Some(w) = watcher_slot.as_mut()
        {
            for path in &sync_paths {
                if path.exists() {
                    let _ = w.watch(path, RecursiveMode::Recursive);
                }
            }
        }

        let _ = db;

        Ok(rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::config::ParseOptions;
    use lofty::file::AudioFile;
    use lofty::probe::Probe;
    use std::io::BufReader;
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;
    use walkdir::WalkDir;

    #[test]
    #[ignore]
    fn find_duplicate_audio() {
        let root = std::env::var("VLEER_BENCH_DIR").expect("set VLEER_BENCH_DIR");
        let files: Vec<PathBuf> = WalkDir::new(&root)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file() && Scanner::is_audio_file(e.path()))
            .map(|e| e.path().to_path_buf())
            .collect();
        println!("{} files", files.len());

        let hashes: Vec<(String, PathBuf)> = process_pool().install(|| {
            files
                .par_iter()
                .filter_map(|p| {
                    crate::data::metadata::read_track(p)
                        .ok()
                        .map(|(_, h)| (h, p.clone()))
                })
                .collect()
        });

        let mut by_hash: HashMap<String, Vec<PathBuf>> = HashMap::new();
        for (hash, path) in hashes {
            by_hash.entry(hash).or_default().push(path);
        }

        let mut dupes: Vec<(&String, &Vec<PathBuf>)> = by_hash
            .iter()
            .filter(|(_, paths)| paths.len() > 1)
            .collect();
        dupes.sort_by_key(|(_, paths)| std::cmp::Reverse(paths.len()));

        let dup_files: usize = dupes.iter().map(|(_, p)| p.len()).sum();
        let excess: usize = dupes.iter().map(|(_, p)| p.len() - 1).sum();
        println!(
            "{} distinct hashes with duplicates, {} files involved, {} excess (would collapse to 1 row each)",
            dupes.len(),
            dup_files,
            excess
        );
        for (hash, paths) in dupes {
            println!("hash {hash} ({} files):", paths.len());
            for p in paths {
                println!("  {}", p.display());
            }
        }
    }

    #[test]
    #[ignore]
    fn bench_process_pool_flat() {
        let root = std::env::var("VLEER_BENCH_DIR").expect("set VLEER_BENCH_DIR");
        let files: Vec<PathBuf> = WalkDir::new(&root)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file() && Scanner::is_audio_file(e.path()))
            .map(|e| e.path().to_path_buf())
            .collect();
        println!("{} files", files.len());

        let empty = HashMap::new();
        let started = Instant::now();
        let count = process_pool().install(|| {
            files
                .par_iter()
                .map(|p| process_one_file(p, &empty, true))
                .count()
        });
        let elapsed = started.elapsed();
        println!(
            "flat process_pool: {count} files in {elapsed:?} ({:?}/file)",
            elapsed / files.len().max(1) as u32
        );
    }

    #[test]
    #[ignore]
    fn reproduce_real_scan_stats() {
        let root = std::env::var("VLEER_BENCH_DIR").expect("set VLEER_BENCH_DIR");
        let mut files: Vec<PathBuf> = WalkDir::new(&root)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file() && Scanner::is_audio_file(e.path()))
            .map(|e| e.path().to_path_buf())
            .collect();
        files.sort();

        let empty = HashMap::new();
        let tracks: Vec<ScannedTrack> = files
            .iter()
            .filter_map(|p| process_one_file(p, &empty, true))
            .filter_map(|(t, _)| t)
            .collect();

        let db_path =
            std::path::PathBuf::from(format!("/tmp/vleer_repro_{}.db", std::process::id()));
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
        let db = Database::new(&db_path).unwrap();

        let paths: Vec<String> = tracks
            .iter()
            .map(|t| t.path.to_string_lossy().into_owned())
            .collect();
        let artists: Vec<Vec<&str>> = tracks
            .iter()
            .map(|t| t.metadata.artists.iter().map(|s| s.as_str()).collect())
            .collect();
        let genres: Vec<Vec<&str>> = tracks
            .iter()
            .map(|t| t.metadata.genres.iter().map(|s| s.as_str()).collect())
            .collect();
        let batch: Vec<BatchTrack<'_>> = tracks
            .iter()
            .enumerate()
            .map(|(i, t)| BatchTrack {
                title: t.metadata.title.as_deref().unwrap_or("Unknown"),
                artists: &artists[i],
                genres: &genres[i],
                album: t.metadata.album.as_deref(),
                album_artist: t.metadata.album_artist.as_deref(),
                file_path: &paths[i],
                audio_hash: &t.audio_hash,
                format: None,
                bitrate: None,
                duration: t.metadata.duration.as_millis() as i32,
                track_number: t.metadata.track_number.map(|n| n as i32),
                year: t.metadata.year,
                recheck_image: t.recheck_image,
                file_size: t.file_size,
                file_modified: t.file_modified,
                lufs: t.metadata.lufs,
                isrc: t.metadata.isrc.as_deref(),
                upc: t.metadata.upc.as_deref(),
                omm_song_id: None,
                omm_album_id: None,
                omm_artist_id: None,
                disc_number: None,
                mbid: None,
            })
            .collect();

        let added = db.upsert_tracks(&batch, &mut ScanCache::default()).unwrap();
        let real_count = db.count_songs(None).unwrap();
        println!(
            "files: {}, tracks read: {}, added: {}, rows in db: {}",
            files.len(),
            tracks.len(),
            added,
            real_count
        );
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
    }

    fn bench_files() -> Vec<PathBuf> {
        let root = std::env::var("VLEER_BENCH_DIR").expect("set VLEER_BENCH_DIR");
        WalkDir::new(root)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file() && Scanner::is_audio_file(e.path()))
            .map(|e| e.path().to_path_buf())
            .collect()
    }

    fn timed(paths: &[PathBuf], threads: usize, f: fn(&Path)) -> std::time::Duration {
        let next = AtomicUsize::new(0);
        let t = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= paths.len() {
                            break;
                        }
                        f(&paths[i]);
                    }
                });
            }
        });
        t.elapsed()
    }

    fn stat_only(path: &Path) {
        let _ = std::fs::metadata(path).map(|m| m.len());
    }

    fn read_tags(path: &Path, art: bool) {
        read_with(path, ParseOptions::new().read_cover_art(art));
    }

    fn read_with(path: &Path, options: ParseOptions) {
        let Ok(file) = std::fs::File::open(path) else {
            return;
        };
        let probe = Probe::new(BufReader::with_capacity(64 * 1024, file));
        if let Ok(guessed) = probe.guess_file_type() {
            let _ = guessed
                .options(options)
                .read()
                .map(|f| f.properties().duration());
        }
    }

    fn read_no_art(path: &Path) {
        read_tags(path, false);
    }

    fn read_no_properties(path: &Path) {
        read_with(
            path,
            ParseOptions::new()
                .read_cover_art(false)
                .read_properties(false),
        );
    }

    fn read_with_art(path: &Path) {
        read_tags(path, true);
    }

    #[test]
    #[ignore]
    fn bench_scan_phases() {
        let paths = bench_files();
        println!("\n{} audio files\n", paths.len());
        let only: Option<String> = std::env::var("VLEER_BENCH_ONLY").ok();
        let threads_list: Vec<usize> = std::env::var("VLEER_BENCH_THREADS")
            .ok()
            .map(|v| v.split(',').filter_map(|t| t.trim().parse().ok()).collect())
            .unwrap_or_else(|| vec![1, 8, 32]);

        for (name, f) in [
            ("stat only     ", stat_only as fn(&Path)),
            ("tags, no props", read_no_properties as fn(&Path)),
            ("tags, no art  ", read_no_art as fn(&Path)),
            ("tags + art    ", read_with_art as fn(&Path)),
        ] {
            if let Some(only) = &only
                && !name.contains(only.as_str())
            {
                continue;
            }
            for threads in threads_list.iter().copied() {
                println!("{name} t={threads:<3} {:>12.2?}", timed(&paths, threads, f));
            }
            println!();
        }
    }
}
