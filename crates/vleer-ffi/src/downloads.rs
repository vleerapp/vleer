use std::collections::HashSet;

use vleer_core::data::downloads::downloads_dir;
use vleer_core::data::models::{Cuid, Origin};
use vleer_core::status::status;

use crate::core::{VleerCore, ids};
use crate::types::ItemKind;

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

#[derive(Debug, Clone, uniffi::Record)]
pub struct SourceMarker {
    pub icon: String,
    pub label: String,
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
        let download = (origin.streamed as usize > pending).then(|| {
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
        let songs = self.download_targets(kind, &Cuid::from(id));
        let setting = self.config.get().servers.download.clone();
        self.downloads.request(self.db.clone(), songs, setting);
    }

    pub fn remove_download(&self, kind: ItemKind, id: String) {
        let songs = self.download_targets(kind, &Cuid::from(id));
        self.downloads.remove(&self.db, &songs);
    }

    pub fn download_state(&self, song_ids: Vec<String>) -> DownloadState {
        let songs: HashSet<Cuid> = ids(song_ids).into_iter().collect();
        let (mut streamed, mut downloaded) = (0, 0);
        for song in &songs {
            let origin = self.db.song_origin(song);
            streamed += origin.streamed as usize;
            downloaded += origin.downloaded as usize;
        }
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
        } else if streamed > 0 {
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
        let setting = self.config.get().servers.download.clone();
        self.downloads
            .request(self.db.clone(), ids(song_ids), setting);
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

    pub fn source_marker(&self, kind: ItemKind, id: String) -> Option<SourceMarker> {
        let origin = self.origin(kind, &Cuid::from(id));
        if !origin.visible() {
            return None;
        }
        let icon = match &origin.hosts {
            Some(hosts) if hosts.is_empty() => "local",
            Some(_) => "remote",
            None if origin.streamed > 0 => "remote",
            None if origin.downloaded > 0 => "downloaded",
            None if origin.local > 0 || origin.has_local_files => "local",
            None => return None,
        };
        Some(SourceMarker {
            icon: icon.to_string(),
            label: origin.describe(),
        })
    }
}
