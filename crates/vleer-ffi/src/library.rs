use std::collections::HashSet;
use std::path::Path;

use vleer_core::data::config::Config;
use vleer_core::data::scanner::{
    expand_scan_paths, expand_tilde, forget_missing, missing_count_in, missing_paths,
};
use vleer_core::events::BackgroundUiEvent;

use crate::core::{Result, VleerCore};

#[derive(Debug, Clone, uniffi::Record)]
pub struct ScanFolder {
    pub path: String,
    pub missing: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MissingFile {
    pub path: String,
    pub relative_path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub image_id: Option<String>,
}

pub(crate) fn drop_default_folder(config: &Config) {
    let Some(default) = dirs::audio_dir().map(|dir| dir.to_string_lossy().into_owned()) else {
        return;
    };
    if config.get().library.paths == [default.clone()] && !Path::new(&default).exists() {
        config.set(|settings| settings.library.paths.clear());
    }
}

impl VleerCore {
    fn set_folders(&self, change: impl FnOnce(&mut Vec<String>)) {
        self.config
            .set(|settings| change(&mut settings.library.paths));
        self.scanner
            .update_scan_paths(expand_scan_paths(&self.config.get().library.paths));
    }
}

#[uniffi::export]
impl VleerCore {
    pub fn scan_folders(&self) -> Vec<ScanFolder> {
        self.config
            .get()
            .library
            .paths
            .iter()
            .map(|path| ScanFolder {
                path: path.clone(),
                missing: missing_count_in(path) as u64,
            })
            .collect()
    }

    pub fn add_scan_folder(&self, path: String) {
        if self.config.get().library.paths.contains(&path) {
            return;
        }
        self.set_folders(|paths| paths.push(path));
        self.rescan();
    }

    pub fn remove_scan_folder(&self, path: String) {
        let dir = expand_tilde(&path).to_string_lossy().into_owned();
        self.set_folders(|paths| paths.retain(|existing| existing != &path));
        let (scanner, db, notifier) =
            (self.scanner.clone(), self.db.clone(), self.notifier.clone());
        self.executor
            .spawn(async move {
                if scanner
                    .delete_path_exclusive(&db, &dir)
                    .await
                    .is_ok_and(|deleted| deleted > 0)
                {
                    notifier.notify(BackgroundUiEvent::LibraryDataChanged);
                    notifier.notify(BackgroundUiEvent::QueueChanged);
                }
            })
            .detach();
    }

    pub fn relocate_scan_folder(&self, old: String, new: String) -> Result<()> {
        if old == new {
            return Ok(());
        }
        futures::executor::block_on(self.scanner.relocate_path_exclusive(&self.db, &old, &new))?;
        self.set_folders(|paths| {
            if paths.contains(&new) {
                paths.retain(|path| path != &old);
            } else if let Some(slot) = paths.iter_mut().find(|path| **path == old) {
                *slot = new;
            }
        });
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        self.queue_changed();
        Ok(())
    }

    pub fn rescan(&self) {
        self.scan(false);
    }

    pub fn force_rescan(&self) {
        self.scan(true);
    }

    pub fn refetch_metadata(&self) {
        self.jobs.start(&self.db, true);
    }

    pub fn missing_files(&self, folder: String) -> Result<Vec<MissingFile>> {
        let root = expand_tilde(&folder).to_string_lossy().into_owned();
        let missing: HashSet<String> = missing_paths().into_iter().collect();
        Ok(self
            .db
            .get_library_files_in_dir(&root)?
            .into_iter()
            .filter(|file| missing.contains(&file.file_path))
            .map(|file| MissingFile {
                relative_path: file
                    .file_path
                    .strip_prefix(root.trim_end_matches('/'))
                    .unwrap_or(&file.file_path)
                    .trim_start_matches('/')
                    .to_string(),
                path: file.file_path,
                title: file.title,
                artist: file.artist,
                album: file.album,
                image_id: file.image_id,
            })
            .collect())
    }

    pub fn forget_missing_files(&self, paths: Vec<String>) -> Result<()> {
        futures::executor::block_on(self.scanner.delete_files_exclusive(&self.db, &paths))?;
        forget_missing(&paths.into_iter().collect());
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        self.queue_changed();
        Ok(())
    }
}

impl VleerCore {
    fn scan(&self, force: bool) {
        if self.config.get().library.paths.is_empty() {
            return;
        }
        let (scanner, db, config, telemetry, notifier) = (
            self.scanner.clone(),
            self.db.clone(),
            self.config.clone(),
            self.telemetry.clone(),
            self.notifier.clone(),
        );
        let jobs = self.jobs.clone();
        self.executor
            .spawn(async move {
                let result = if force {
                    scanner.force_scan(&db).await
                } else {
                    scanner.scan(&db).await
                };
                let Ok(stats) = result else {
                    return;
                };
                if stats.added > 0 || stats.updated > 0 || stats.removed > 0 {
                    telemetry.submit(&db, &config);
                    notifier.notify(BackgroundUiEvent::LibraryDataChanged);
                    jobs.start(&db, false);
                }
            })
            .detach();
    }
}
