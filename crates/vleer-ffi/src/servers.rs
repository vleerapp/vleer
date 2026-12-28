use vleer_core::data::models::{Cuid, Server, SourceBadge};
use vleer_core::data::streaming::APPLE_PLAYABLE;
use vleer_core::data::sync::{AppleLogin, ConnectStatus, Login, ServerStatus};
use vleer_core::events::BackgroundUiEvent;

use crate::core::{Result, VleerCore};
use crate::types::{ConnectState, ServerInfo};

#[derive(Debug, Clone, uniffi::Record)]
pub struct ServerDraft {
    pub name: String,
    pub url: String,
    pub username: String,
    pub password: String,
    pub api_key: String,
    pub allow_plain_password: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ServerState {
    pub detail: String,
    pub ratio: Option<f32>,
    pub failed: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ServerOnlySongs {
    pub songs: i64,
    pub used: i64,
}

fn detail(server: &Server, status: Option<&ServerStatus>) -> String {
    let songs = format!(
        "{} song{}",
        server.song_count,
        if server.song_count == 1 { "" } else { "s" }
    );
    match status {
        Some(ServerStatus::Syncing(progress)) => match (progress.songs, progress.total) {
            (songs, Some(total)) if progress.stage.starts_with("Downloading") && songs > 0 => {
                format!("Syncing: {songs} of {total} songs")
            }
            _ => format!("Syncing: {}", progress.stage.to_lowercase()),
        },
        Some(ServerStatus::Failed(error)) => format!("Error: {error}"),
        None => {
            let state = if server.last_synced.is_none() {
                "Not synced yet".to_string()
            } else {
                songs
            };
            if server.kind.has_address() {
                format!("{} · {state}", server.url)
            } else {
                state
            }
        }
    }
}

#[uniffi::export]
impl VleerCore {
    pub fn servers(&self) -> Result<Vec<ServerInfo>> {
        Ok(self
            .db
            .get_servers()?
            .into_iter()
            .filter(|server| !self.sync.is_removing(&server.id))
            .map(|server| {
                let tag = self.db.source_tag(&server.name, server.kind);
                let badge = SourceBadge::server(&tag).into();
                ServerInfo::new(server, badge)
            })
            .collect())
    }

    pub fn server_state(&self, server_id: String) -> Result<Option<ServerState>> {
        let id = Cuid::from(server_id);
        let Some(server) = self
            .db
            .get_servers()?
            .into_iter()
            .find(|server| server.id == id)
        else {
            return Ok(None);
        };
        let status = self.sync.status(&id);
        Ok(Some(ServerState {
            detail: detail(&server, status.as_ref()),
            ratio: match &status {
                Some(ServerStatus::Syncing(progress)) => progress.ratio,
                _ => None,
            },
            failed: matches!(status, Some(ServerStatus::Failed(_))),
        }))
    }

    pub fn save_server(&self, server_id: Option<String>, draft: ServerDraft) {
        self.sync.save_server(
            self.db.clone(),
            server_id.map(Cuid::from),
            Login {
                name: draft.name.trim().to_string(),
                url: draft.url.trim().to_string(),
                username: draft.username.trim().to_string(),
                password: draft.password,
                api_key: draft.api_key.trim().to_string(),
                allow_plain_password: draft.allow_plain_password,
            },
        );
    }

    pub fn connect_apple(&self, server_id: Option<String>, music_token: String) {
        self.sync.connect_apple(
            self.db.clone(),
            server_id.map(Cuid::from),
            AppleLogin::MusicToken(music_token),
        );
    }

    pub fn apple_playable(&self) -> bool {
        APPLE_PLAYABLE
    }

    pub fn connect_apple_account(
        &self,
        server_id: Option<String>,
        apple_id: String,
        password: String,
    ) {
        self.sync.connect_apple(
            self.db.clone(),
            server_id.map(Cuid::from),
            AppleLogin::Account { apple_id, password },
        );
    }

    pub fn connect_state(&self) -> ConnectState {
        let status = self.sync.connect_status().1;
        let needs_plain_password = status.needs_plain_password();
        match status {
            ConnectStatus::Idle => ConnectState::Idle,
            ConnectStatus::Connecting => ConnectState::Connecting,
            ConnectStatus::Connected { .. } => ConnectState::Connected,
            ConnectStatus::Failed(message) => ConnectState::Failed {
                message,
                needs_plain_password,
            },
        }
    }

    pub fn reset_connect_state(&self) {
        self.sync.reset_connect_status();
    }

    pub fn songs_only_on_server(&self, server_id: String) -> Result<ServerOnlySongs> {
        let (songs, used) = self.db.count_songs_only_on_server(&Cuid::from(server_id))?;
        Ok(ServerOnlySongs { songs, used })
    }

    pub fn remove_server(&self, server_id: String) {
        self.sync
            .remove_server(self.db.clone(), Cuid::from(server_id));
    }

    pub fn sync_server(&self, server_id: String) {
        self.sync.sync_one(self.db.clone(), Cuid::from(server_id));
    }

    pub fn set_server_scrobbles(&self, server_id: String, scrobbles: bool) -> Result<()> {
        self.db
            .set_server_scrobbles(&Cuid::from(server_id), scrobbles)?;
        self.notifier.notify(BackgroundUiEvent::ServerConfigChanged);
        self.notifier.notify(BackgroundUiEvent::ServersChanged);
        Ok(())
    }

    pub fn sync_all(&self) {
        self.sync.sync_all(self.db.clone(), true);
    }

    pub fn refresh_servers(&self) {
        self.sync.refresh(self.db.clone());
    }
}
