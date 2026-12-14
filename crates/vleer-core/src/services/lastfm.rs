use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::executor::Executor;
use anyhow::{Result, anyhow, bail};
use serde::Deserialize;
use tracing::debug;
use ureq::Agent;

use crate::data::config::Config;
use crate::data::db::Database;
use crate::data::models::Cuid;
use crate::media::playback::Playback;
use crate::media::queue::Queue;
use crate::services::listenbrainz::ListenbrainzClient;

const API_KEY: &str = match option_env!("LASTFM_API_KEY") {
    Some(v) => v,
    None => "",
};
const API_SECRET: &str = match option_env!("LASTFM_API_SECRET") {
    Some(v) => v,
    None => "",
};

const API_ROOT: &str = "https://ws.audioscrobbler.com/2.0/";
const AUTH_ROOT: &str = "https://www.last.fm/api/auth/";
const MIN_SCROBBLE_DURATION_SECS: i32 = 30;

#[derive(Clone, Debug, Default)]
pub enum LastfmAuthStatus {
    #[default]
    Idle,
    Connecting,
    WaitingForBrowser,
    Error(String),
}

gpui_global!(LastfmAuthStatus);

fn sign(params: &BTreeMap<&str, String>) -> String {
    let mut s = String::new();
    for (k, v) in params {
        s.push_str(k);
        s.push_str(v);
    }
    s.push_str(API_SECRET);
    format!("{:x}", md5::compute(s.as_bytes()))
}

#[derive(Deserialize)]
struct TokenResponse {
    token: String,
}

#[derive(Deserialize)]
struct SessionResponse {
    session: SessionInner,
}

#[derive(Deserialize)]
struct SessionInner {
    key: String,
    name: String,
}

#[derive(Clone)]
pub struct LastfmClient {
    agent: Agent,
}

gpui_global!(LastfmClient);

impl Default for LastfmClient {
    fn default() -> Self {
        Self::new()
    }
}

impl LastfmClient {
    pub fn new() -> Self {
        let agent: Agent = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(8)))
            .build()
            .into();
        Self { agent }
    }

    pub fn is_configured() -> bool {
        !API_KEY.is_empty() && !API_SECRET.is_empty()
    }

    pub fn auth_url(token: &str) -> String {
        format!("{AUTH_ROOT}?api_key={API_KEY}&token={token}")
    }

    pub fn request_token(&self) -> Result<String> {
        if !Self::is_configured() {
            bail!("Last.fm integration is not configured");
        }

        let mut params = BTreeMap::new();
        params.insert("api_key", API_KEY.to_string());
        params.insert("method", "auth.getToken".to_string());
        let sig = sign(&params);

        let resp: TokenResponse = self
            .agent
            .get(API_ROOT)
            .query("api_key", API_KEY)
            .query("method", "auth.getToken")
            .query("api_sig", &sig)
            .query("format", "json")
            .call()
            .map_err(|e| anyhow!("last.fm request failed: {e}"))?
            .body_mut()
            .read_json()
            .map_err(|e| anyhow!("last.fm response parse failed: {e}"))?;

        Ok(resp.token)
    }

    pub fn get_session(&self, token: &str) -> Result<(String, String)> {
        let mut params = BTreeMap::new();
        params.insert("api_key", API_KEY.to_string());
        params.insert("method", "auth.getSession".to_string());
        params.insert("token", token.to_string());
        let sig = sign(&params);

        let resp: SessionResponse = self
            .agent
            .get(API_ROOT)
            .query("api_key", API_KEY)
            .query("method", "auth.getSession")
            .query("token", token)
            .query("api_sig", &sig)
            .query("format", "json")
            .call()
            .map_err(|e| anyhow!("last.fm auth failed: {e}"))?
            .body_mut()
            .read_json()
            .map_err(|e| anyhow!("last.fm response parse failed: {e}"))?;

        Ok((resp.session.key, resp.session.name))
    }

    fn signed_form(&self, mut params: BTreeMap<&str, String>) -> Vec<(String, String)> {
        let sig = sign(&params);
        params.insert("format", "json".to_string());
        let mut form: Vec<(String, String)> = params
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        form.push(("api_sig".to_string(), sig));
        form
    }

    pub fn update_now_playing(
        &self,
        session_key: &str,
        artist: &str,
        track: &str,
        album: Option<&str>,
        duration: i32,
    ) {
        let mut params = BTreeMap::new();
        params.insert("api_key", API_KEY.to_string());
        params.insert("method", "track.updateNowPlaying".to_string());
        params.insert("sk", session_key.to_string());
        params.insert("artist", artist.to_string());
        params.insert("track", track.to_string());
        if let Some(album) = album {
            params.insert("album", album.to_string());
        }
        if duration > 0 {
            params.insert("duration", duration.to_string());
        }

        let form = self.signed_form(params);
        if let Err(e) = self.agent.post(API_ROOT).send_form(form) {
            debug!("last.fm updateNowPlaying failed: {e}");
        }
    }

    pub fn scrobble(
        &self,
        session_key: &str,
        artist: &str,
        track: &str,
        album: Option<&str>,
        timestamp: i64,
        duration: i32,
    ) {
        let mut params = BTreeMap::new();
        params.insert("api_key", API_KEY.to_string());
        params.insert("method", "track.scrobble".to_string());
        params.insert("sk", session_key.to_string());
        params.insert("artist", artist.to_string());
        params.insert("track", track.to_string());
        params.insert("timestamp", timestamp.to_string());
        if let Some(album) = album {
            params.insert("album", album.to_string());
        }
        if duration > 0 {
            params.insert("duration", duration.to_string());
        }

        let form = self.signed_form(params);
        if let Err(e) = self.agent.post(API_ROOT).send_form(form) {
            debug!("last.fm scrobble failed: {e}");
        }
    }
}

struct CachedSongInfo {
    title: String,
    artist: String,
    album: Option<String>,
    duration: i32,
    started_at: i64,
    now_playing_sent: bool,
    scrobbled: bool,
    route: Option<crate::data::models::ScrobbleRoute>,
}

pub trait PlaybackProbe: Send + 'static {
    fn current_song_id(&self) -> Option<Cuid>;
    fn position(&self) -> f32;
    fn is_paused(&self) -> bool;
}

impl PlaybackProbe for (Queue, Playback) {
    fn current_song_id(&self) -> Option<Cuid> {
        self.0.get_current_song_id()
    }

    fn position(&self) -> f32 {
        self.1.get_position()
    }

    fn is_paused(&self) -> bool {
        self.1.get_paused()
    }
}

pub struct LastfmScrobbler {}

impl LastfmScrobbler {
    pub fn start(
        executor: Executor,
        db: Database,
        config: Config,
        probe: impl PlaybackProbe,
        lastfm_client: LastfmClient,
        listenbrainz_client: ListenbrainzClient,
    ) {
        let bg = executor.clone();
        executor
            .spawn(async move {
                let mut cached_song_id: Option<Cuid> = None;
                let mut cached_song_info: Option<CachedSongInfo> = None;
                let mut last_scrobble_retry =
                    std::time::Instant::now() - std::time::Duration::from_secs(60);

                loop {
                    bg.timer(std::time::Duration::from_secs(2)).await;

                    if last_scrobble_retry.elapsed() >= std::time::Duration::from_secs(60) {
                        last_scrobble_retry = std::time::Instant::now();
                        let retry_db = db.clone();
                        bg.spawn(async move { retry_pending_scrobbles(&retry_db) })
                            .detach();
                    }

                    let (session_key, listenbrainz, threshold) = {
                        let cfg = config.get();
                        let session_key = cfg
                            .integrations
                            .lastfm
                            .session_key
                            .clone()
                            .filter(|_| LastfmClient::is_configured());
                        let lb = &cfg.integrations.listenbrainz;
                        let listenbrainz = lb.token.clone().map(|t| (lb.url.clone(), t));
                        (
                            session_key,
                            listenbrainz,
                            cfg.integrations.lastfm.scrobble_threshold,
                        )
                    };
                    let song_id = probe.current_song_id();

                    if song_id != cached_song_id {
                        cached_song_id = song_id.clone();

                        cached_song_info = match &song_id {
                            Some(id) => match db.get_song(id) {
                                Ok(Some(song)) => {
                                    let artist = song.artists.join(", ");
                                    let album = song
                                        .album_id
                                        .as_ref()
                                        .and_then(|album_id| db.get_album(album_id).ok().flatten())
                                        .map(|a| a.title);
                                    Some(CachedSongInfo {
                                        title: song.title,
                                        artist,
                                        album,
                                        duration: song.duration / 1000,
                                        started_at: unix_now_i64(),
                                        now_playing_sent: false,
                                        scrobbled: false,
                                        route: db.scrobble_route(id).ok().flatten(),
                                    })
                                }
                                _ => None,
                            },
                            None => None,
                        };
                    }

                    let Some(info) = cached_song_info.as_mut() else {
                        continue;
                    };

                    if info.artist.is_empty() {
                        continue;
                    }
                    let (session_key, listenbrainz) = match &info.route {
                        Some(route) => (
                            session_key.filter(|_| !route.scrobbles),
                            listenbrainz.filter(|_| !route.scrobbles),
                        ),
                        None => (session_key, listenbrainz),
                    };
                    if session_key.is_none() && listenbrainz.is_none() && info.route.is_none() {
                        continue;
                    }

                    let (position, is_paused) = (probe.position(), probe.is_paused());

                    if is_paused {
                        continue;
                    }

                    let client = lastfm_client.clone();
                    let lb_client = listenbrainz_client.clone();

                    if !info.now_playing_sent {
                        info.now_playing_sent = true;
                        let client = client.clone();
                        let lb_client = lb_client.clone();
                        let session_key = session_key.clone();
                        let listenbrainz = listenbrainz.clone();
                        let title = info.title.clone();
                        let artist = info.artist.clone();
                        let album = info.album.clone();
                        let duration = info.duration;
                        let route = info.route.clone();
                        let server_db = db.clone();
                        bg.spawn(async move {
                            send_to_server(&server_db, route.as_ref(), None, false);
                            if let Some(session_key) = session_key {
                                client.update_now_playing(
                                    &session_key,
                                    &artist,
                                    &title,
                                    album.as_deref(),
                                    duration,
                                );
                            }
                            if let Some((url, token)) = listenbrainz {
                                lb_client.update_now_playing(
                                    &url,
                                    &token,
                                    &artist,
                                    &title,
                                    album.as_deref(),
                                    duration,
                                );
                            }
                        })
                        .detach();
                    }

                    let scrobble_at = info.duration as f32 * threshold;
                    if !info.scrobbled
                        && info.duration >= MIN_SCROBBLE_DURATION_SECS
                        && position >= scrobble_at
                    {
                        info.scrobbled = true;
                        let client = client.clone();
                        let lb_client = lb_client.clone();
                        let session_key = session_key.clone();
                        let listenbrainz = listenbrainz.clone();
                        let title = info.title.clone();
                        let artist = info.artist.clone();
                        let album = info.album.clone();
                        let duration = info.duration;
                        let started_at = info.started_at;
                        let route = info.route.clone();
                        let server_db = db.clone();
                        let song_for_scrobble = song_id.clone();
                        bg.spawn(async move {
                            let unreachable = send_to_server(
                                &server_db,
                                route.as_ref(),
                                Some(started_at * 1000),
                                true,
                            );
                            if unreachable
                                && let (Some(song), Some(route)) = (song_for_scrobble, route)
                            {
                                let _ =
                                    server_db.mark_scrobble_pending(&song, &route.choice.server.id);
                            }
                            if let Some(session_key) = session_key {
                                client.scrobble(
                                    &session_key,
                                    &artist,
                                    &title,
                                    album.as_deref(),
                                    started_at,
                                    duration,
                                );
                            }
                            if let Some((url, token)) = listenbrainz {
                                lb_client.scrobble(
                                    &url,
                                    &token,
                                    &artist,
                                    &title,
                                    album.as_deref(),
                                    started_at,
                                    duration,
                                );
                            }
                        })
                        .detach();
                    }
                }
            })
            .detach();
    }
}

fn send_to_server(
    db: &Database,
    route: Option<&crate::data::models::ScrobbleRoute>,
    started_ms: Option<i64>,
    submission: bool,
) -> bool {
    let Some(route) = route else {
        return false;
    };
    let sent = crate::data::streaming::client_for(db, &route.choice)
        .and_then(|client| client.scrobble(&route.choice.remote_id, started_ms, submission));
    match sent {
        Ok(()) => false,
        Err(e) => {
            debug!("server scrobble failed: {e}");
            submission && crate::data::subsonic::is_unreachable(&e)
        }
    }
}

fn retry_pending_scrobbles(db: &Database) {
    let pending = match db.pending_scrobbles() {
        Ok(pending) => pending,
        Err(e) => {
            debug!("could not list queued scrobbles: {e}");
            return;
        }
    };
    if pending.is_empty() {
        return;
    }
    let servers = db.get_servers().unwrap_or_default();
    for (event_id, server_id, remote_id, started_ms) in pending {
        let Some(server) = servers
            .iter()
            .find(|server| server.id == server_id)
            .cloned()
        else {
            let _ = db.mark_event_scrobbled(&event_id);
            continue;
        };
        let choice = crate::data::models::RemoteChoice {
            server,
            remote_id,
            format: None,
            bitrate: None,
        };
        let result = crate::data::streaming::client_for(db, &choice)
            .and_then(|client| client.scrobble(&choice.remote_id, Some(started_ms), true));
        match result {
            Ok(()) => {
                debug!("resent queued scrobble to {}", choice.server.name);
                let _ = db.mark_event_scrobbled(&event_id);
            }
            Err(e) if crate::data::subsonic::is_unreachable(&e) => {
                debug!("server still unreachable, keeping queued scrobble");
            }
            Err(e) => {
                debug!("dropping queued scrobble: {e}");
                let _ = db.mark_event_scrobbled(&event_id);
            }
        }
    }
}

fn unix_now_i64() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
