use std::collections::HashSet;

use vleer_core::data::downloads::downloads_dir;
use vleer_core::data::models::{Cuid, Origin};
use vleer_core::data::streaming::APPLE_PLAYABLE;
use vleer_core::status::status;

use crate::core::{VleerCore, ids};
use crate::types::{ItemKind, SourceBadges};

#[derive(Debug, Clone, uniffi::Record)]
pub struct DownloadMenu {
    pub download: Option<String>,
    pub remove: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DownloadState {
    Unavailable,
    Available,
    Pending { downloaded: u32, pending: u32 },
    Downloaded,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct DownloadActivity {
    pub pending: Vec<String>,
    pub current: Option<String>,
    pub ratio: f32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct DownloadUsage {
    pub count: u64,
    pub bytes: u64,
}

impl VleerCore {
    fn origin(&self, kind: ItemKind, id: &Cuid) -> Origin {
        match kind {
            ItemKind::Song => self.db.song_origin(id),
            ItemKind::Album => self.db.album_origin(id),
            ItemKind::Artist => self.db.artist_origin(id),
            ItemKind::Playlist => self.db.playlist_origin(id),
        }
    }

    fn request_downloads(&self, songs: Vec<Cuid>) {
        let setting = self.config.get().servers.download.clone();
        self.downloads.request(self.db.clone(), songs, setting);
    }

    fn download_targets(&self, kind: ItemKind, id: &Cuid) -> Vec<Cuid> {
        match kind {
            ItemKind::Song => vec![id.clone()],
            ItemKind::Album => self
                .db
                .get_album_songs(id)
                .unwrap_or_default()
                .into_iter()
                .map(|song| song.id)
                .collect(),
            ItemKind::Playlist => self.db.playlist_songs_in_order(id).unwrap_or_default(),
            ItemKind::Artist => Vec::new(),
        }
    }
}

#[uniffi::export]
impl VleerCore {
    pub fn download_menu(&self, kind: ItemKind, id: String) -> DownloadMenu {
        let id = Cuid::from(id);
        let origin = self.origin(kind, &id);
        let songs = self.download_targets(kind, &id);
        let pending = self
            .db
            .pending_downloads()
            .unwrap_or_default()
            .iter()
            .filter(|download| songs.contains(&download.song_id))
            .count();
        let noun = if kind == ItemKind::Album {
            "album"
        } else {
            "songs"
        };
        let downloadable = self
            .db
            .downloadable_songs(&songs, APPLE_PLAYABLE)
            .unwrap_or_default()
            .len();
        let download = (downloadable > pending).then(|| {
            if origin.songs == 1 {
                "Download".to_string()
            } else {
                format!("Download {noun}")
            }
        });
        let remove = (origin.downloaded > 0 || pending > 0).then(|| {
            match (origin.downloaded > 0, origin.songs == 1) {
                (true, true) => "Remove download",
                (true, false) => "Remove downloads",
                (false, true) => "Cancel download",
                (false, false) => "Cancel downloads",
            }
            .to_string()
        });
        DownloadMenu { download, remove }
    }

    pub fn download(&self, kind: ItemKind, id: String) {
        self.request_downloads(self.download_targets(kind, &Cuid::from(id)));
    }

    pub fn remove_download(&self, kind: ItemKind, id: String) {
        let songs = self.download_targets(kind, &Cuid::from(id));
        self.downloads.remove(&self.db, &songs);
    }

    pub fn download_state(&self, song_ids: Vec<String>) -> DownloadState {
        let songs: HashSet<Cuid> = ids(song_ids).into_iter().collect();
        let downloadable = self
            .db
            .downloadable_songs(&songs.iter().cloned().collect::<Vec<_>>(), APPLE_PLAYABLE)
            .unwrap_or_default()
            .len();
        let downloaded: usize = songs
            .iter()
            .map(|song| self.db.song_origin(song).downloaded as usize)
            .sum();
        let pending = self
            .db
            .pending_downloads()
            .unwrap_or_default()
            .iter()
            .filter(|download| songs.contains(&download.song_id))
            .count();
        if pending > 0 {
            DownloadState::Pending {
                downloaded: downloaded as u32,
                pending: pending as u32,
            }
        } else if downloadable > 0 {
            DownloadState::Available
        } else if downloaded > 0 {
            DownloadState::Downloaded
        } else {
            DownloadState::Unavailable
        }
    }

    pub fn download_activity(&self) -> DownloadActivity {
        let pending: Vec<String> = self
            .db
            .pending_downloads()
            .unwrap_or_default()
            .into_iter()
            .map(|download| download.song_id.to_string())
            .collect();
        DownloadActivity {
            current: pending.first().cloned(),
            ratio: status()
                .get("downloads")
                .and_then(|entry| entry.ratio)
                .unwrap_or(0.0),
            pending,
        }
    }

    pub fn download_songs(&self, song_ids: Vec<String>) {
        self.request_downloads(ids(song_ids));
    }

    pub fn remove_song_downloads(&self, song_ids: Vec<String>) {
        self.downloads.remove(&self.db, &ids(song_ids));
    }

    pub fn remove_all_downloads(&self) {
        self.downloads.remove_all(&self.db);
    }

    pub fn resume_downloads(&self) {
        let setting = self.config.get().servers.download.clone();
        self.downloads.start(self.db.clone(), setting);
    }

    pub fn download_usage(&self) -> DownloadUsage {
        let mut usage = DownloadUsage { count: 0, bytes: 0 };
        for entry in std::fs::read_dir(downloads_dir())
            .into_iter()
            .flatten()
            .flatten()
        {
            if entry.path().extension().is_some_and(|ext| ext == "part") {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                usage.count += 1;
                usage.bytes += meta.len();
            }
        }
        usage
    }

    pub fn source_badges(&self, kind: ItemKind, id: String, apple: bool) -> SourceBadges {
        let mut origin = self.origin(kind, &Cuid::from(id));
        if apple && let Some(tag) = self.db.apple_tag() {
            origin = origin.with(tag);
        }
        origin.into()
    }

    pub fn catalog_badges(&self) -> SourceBadges {
        self.db
            .apple_tag()
            .map(|tag| Origin::remote(tag).into())
            .unwrap_or_default()
    }
}
