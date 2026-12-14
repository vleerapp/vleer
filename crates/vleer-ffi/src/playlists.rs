use vleer_core::data::metadata::image_id_for;
use vleer_core::data::models::Cuid;
use vleer_core::events::BackgroundUiEvent;

use crate::core::{Result, VleerCore};
use crate::error::VleerError;
use crate::types::PlaylistInfo;

#[derive(Debug, Clone, uniffi::Record)]
pub struct PlaylistServer {
    pub id: String,
    pub name: String,
    pub linked: bool,
}

#[uniffi::export]
impl VleerCore {
    pub fn playlist_servers(&self, playlist_id: String) -> Result<Vec<PlaylistServer>> {
        let linked = self.db.playlist_server_ids(&Cuid::from(playlist_id))?;
        Ok(self
            .db
            .get_servers()?
            .into_iter()
            .map(|server| PlaylistServer {
                linked: linked.contains(&server.id),
                id: server.id.to_string(),
                name: server.name,
            })
            .collect())
    }

    pub fn upload_playlist(&self, playlist_id: String, server_id: String) {
        self.sync.push_playlist(
            self.db.clone(),
            Cuid::from(playlist_id),
            Cuid::from(server_id),
        );
    }

    pub fn unlink_playlist(&self, playlist_id: String, server_id: String) -> Result<()> {
        self.db
            .stop_syncing_playlist(&Cuid::from(playlist_id), &Cuid::from(server_id))?;
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        Ok(())
    }

    pub fn set_playlist_cover(&self, playlist_id: String, jpeg: Vec<u8>) -> Result<()> {
        let id = Cuid::from(playlist_id);
        let playlist = self
            .db
            .get_playlist(&id)?
            .ok_or_else(|| VleerError::Failed("this playlist no longer exists".into()))?;
        let image_id = image_id_for(&jpeg);
        self.db.upsert_image(&image_id, &jpeg)?;
        self.db
            .upsert_playlist(&id, &playlist.name, Some(&image_id), playlist.pinned)?;
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        Ok(())
    }

    pub fn playlist_info(&self, playlist_id: String) -> Result<Option<PlaylistInfo>> {
        let id = Cuid::from(playlist_id);
        let Some(playlist) = self.db.get_playlist(&id)? else {
            return Ok(None);
        };
        let song_count = self.db.get_playlist_songs(&id)?.len() as i64;
        Ok(Some(PlaylistInfo {
            id: id.to_string(),
            name: playlist.name,
            image_id: playlist.image_id,
            song_count,
        }))
    }

    pub fn create_playlist(&self, name: String) -> Result<PlaylistInfo> {
        let id = Cuid::new();
        self.db.upsert_playlist(&id, name.trim(), None, false)?;
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        Ok(PlaylistInfo {
            id: id.to_string(),
            name: name.trim().to_string(),
            image_id: None,
            song_count: 0,
        })
    }

    pub fn rename_playlist(&self, playlist_id: String, name: String) -> Result<()> {
        let id = Cuid::from(playlist_id);
        let playlist = self
            .db
            .get_playlist(&id)?
            .ok_or_else(|| VleerError::Failed("this playlist no longer exists".into()))?;
        self.db.upsert_playlist(
            &id,
            name.trim(),
            playlist.image_id.as_deref(),
            playlist.pinned,
        )?;
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        Ok(())
    }

    pub fn save_queue_as_playlist(&self, name: String) -> Result<PlaylistInfo> {
        let song_ids = self.queue.get_items();
        let mut playlist = self.create_playlist(name)?;
        let id = Cuid::from(playlist.id.clone());
        for song_id in &song_ids {
            self.db.add_playlist_song(&id, song_id)?;
        }
        playlist.song_count = song_ids.len() as i64;
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        Ok(playlist)
    }

    pub fn queue_clear_upcoming(&self) {
        let current = self.queue.get_current_song_id();
        self.queue.clear();
        self.queue.set_current_playlist_id(None);
        if let Some(current) = current {
            self.queue.add_songs(vec![current]);
        }
        self.queue_changed();
    }
}
