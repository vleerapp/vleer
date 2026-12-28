use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use futures::StreamExt;
use futures::channel::mpsc;
use std::time::{SystemTime, UNIX_EPOCH};
use vleer_core::data::config::Config;
use vleer_core::data::db::Database;
use vleer_core::data::downloads::{DownloadManager, downloads_dir};
use vleer_core::data::jobs::Jobs;
use vleer_core::data::models::{Album, Artist, Cuid, Playlist, Song};
use vleer_core::data::scanner::Scanner;
use vleer_core::data::sync::{self, SyncManager};
use vleer_core::data::telemetry::Telemetry;
use vleer_core::data::{loudness, streaming};
use vleer_core::events::{BackgroundUiEvent, BackgroundUiNotifier};
use vleer_core::executor::Executor;
use vleer_core::media::decoded::DecodedStream;
use vleer_core::media::queue::Queue;
use vleer_core::paths;
use vleer_core::prompt::{self, Answer, Ask};
use vleer_core::services::lastfm::{LastfmClient, LastfmScrobbler};
use vleer_core::services::listenbrainz::ListenbrainzClient;
use vleer_core::services::lrclib::LrclibClient;

use crate::error::VleerError;
use crate::playback::{Probe, SharedReport};
use crate::types::*;

pub(crate) type Result<T> = std::result::Result<T, VleerError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
#[allow(clippy::enum_variant_names)]
pub enum CoreEvent {
    LibraryChanged,
    HomeChanged,
    CoversChanged,
    ServersChanged,
    QueueChanged,
    LoudnessChanged,
    DownloadsChanged,
}

#[cfg(target_os = "android")]
#[uniffi::export(with_foreign)]
pub trait SecretVault: Send + Sync {
    fn save(&self, id: String, secret: String) -> bool;
    fn load(&self, id: String) -> Option<String>;
    fn remove(&self, id: String) -> bool;
}

#[cfg(target_os = "android")]
struct VaultBridge(Arc<dyn SecretVault>);

#[cfg(target_os = "android")]
impl sync::SecretVault for VaultBridge {
    fn save(&self, id: &str, secret: &str) -> bool {
        self.0.save(id.to_string(), secret.to_string())
    }

    fn load(&self, id: &str) -> Option<String> {
        self.0.load(id.to_string())
    }

    fn remove(&self, id: &str) -> bool {
        self.0.remove(id.to_string())
    }
}

#[cfg(target_os = "android")]
#[uniffi::export]
pub fn set_secret_vault(vault: Arc<dyn SecretVault>) {
    sync::set_secret_vault(Box::new(VaultBridge(vault)));
}

#[uniffi::export(with_foreign)]
pub trait ApplePrompter: Send + Sync {
    fn verification_code(&self, title: String, message: String) -> Option<String>;
    fn choose(&self, title: String, message: String, buttons: Vec<String>) -> Option<u32>;
}

#[uniffi::export]
pub fn set_apple_prompter(prompter: Arc<dyn ApplePrompter>) {
    prompt::set_handler(Box::new(move |ask| match ask {
        Ask::Code { title, message } => {
            prompter.verification_code(title, message).map(Answer::Text)
        }
        Ask::Dialog {
            title,
            message,
            buttons,
        } => prompter
            .choose(title, message, buttons)
            .map(|index| Answer::Choice(index as usize)),
    }));
}

#[uniffi::export(with_foreign)]
pub trait CoreListener: Send + Sync {
    fn on_event(&self, event: CoreEvent);
}

pub(crate) fn ids(raw: Vec<String>) -> Vec<Cuid> {
    raw.into_iter().map(Cuid::from).collect()
}

#[derive(uniffi::Object)]
pub struct VleerCore {
    pub(crate) db: Database,
    pub(crate) config: Config,
    pub(crate) queue: Queue,
    pub(crate) sync: SyncManager,
    pub(crate) executor: Executor,
    pub(crate) jobs: Jobs,
    pub(crate) notifier: BackgroundUiNotifier,
    pub(crate) downloads: DownloadManager,
    pub(crate) scanner: Scanner,
    pub(crate) telemetry: Telemetry,
    pub(crate) lrclib: LrclibClient,
    pub(crate) lastfm: LastfmClient,
    pub(crate) listenbrainz: ListenbrainzClient,
    pub(crate) report: SharedReport,
}

#[uniffi::export]
impl VleerCore {
    #[uniffi::constructor]
    pub fn new(
        data_dir: String,
        config_dir: String,
        cache_dir: String,
        listener: Arc<dyn CoreListener>,
    ) -> Result<Arc<Self>> {
        #[cfg(target_os = "android")]
        let writer = paranoid_android::AndroidLogMakeWriter::new("vleer".to_owned());
        #[cfg(not(target_os = "android"))]
        let writer = std::io::stderr;
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new(
                "vleer_core=debug,vleer_ffi=debug,vleer_fairplay=info",
            ))
            .with_ansi(false)
            .with_writer(writer)
            .try_init();
        let (data_dir, config_dir, cache_dir) = (
            PathBuf::from(data_dir),
            PathBuf::from(config_dir),
            PathBuf::from(cache_dir),
        );
        for dir in [&data_dir, &config_dir, &cache_dir] {
            std::fs::create_dir_all(dir)?;
        }
        paths::set_data_dir(data_dir.clone());
        paths::set_cache_dir(cache_dir);

        let db = Database::new(&data_dir.join("library.db"))?;
        let config = Config::load(&config_dir)?;
        crate::library::drop_default_folder(&config);
        let executor = Executor::new();
        let (tx, rx) = mpsc::unbounded();
        let notifier = BackgroundUiNotifier::new(tx);

        let queue = Queue::new(db.clone());

        sync::migrate_file_secrets(&db);
        sync::load_server_config(&mut config.clone(), &db);
        let sync = SyncManager::new(executor.clone(), Some(notifier.clone()), db.clone());

        let downloads = DownloadManager::new(
            executor.clone(),
            Some(notifier.clone()),
            db.clone(),
            config.get().servers.download.clone(),
        );
        let scanner = Scanner::from_config(&config, executor.clone(), Some(notifier.clone()));
        let telemetry = Telemetry::new(executor.clone(), data_dir.clone());
        let lastfm = LastfmClient::new();
        let listenbrainz = ListenbrainzClient::new();
        let report = SharedReport::default();
        LastfmScrobbler::start(
            executor.clone(),
            db.clone(),
            config.clone(),
            Probe(report.clone()),
            lastfm.clone(),
            listenbrainz.clone(),
        );
        if telemetry.version_changed() {
            telemetry.submit(&db, &config);
        }
        let core = Arc::new(Self {
            db,
            config,
            queue,
            sync,
            executor: executor.clone(),
            jobs: Jobs::new(executor.clone(), Some(notifier.clone())),
            notifier,
            downloads,
            scanner,
            telemetry,
            lrclib: LrclibClient::new(),
            lastfm,
            listenbrainz,
            report,
        });
        core.jobs.start(&core.db, false);
        core.start_event_pump(&executor, rx, listener);
        Ok(core)
    }

    pub fn songs(
        &self,
        query: Option<String>,
        order: SongOrder,
        ascending: bool,
        offset: i64,
        limit: i64,
    ) -> Result<Vec<SongInfo>> {
        let songs = self
            .db
            .get_songs(query.as_deref(), order.into(), ascending, offset, limit)?;
        Ok(songs.into_iter().map(Into::into).collect())
    }

    pub fn album_info(&self, album_id: String) -> Result<Option<AlbumInfo>> {
        let id = Cuid::from(album_id);
        let Some(album) = self.db.get_album(&id)? else {
            return Ok(None);
        };
        let year = self
            .db
            .get_album_songs(&id)?
            .iter()
            .find_map(|song| song.date.clone())
            .map(|date| date.chars().take(4).collect::<String>());
        Ok(Some(AlbumInfo {
            id: id.to_string(),
            title: album.title,
            artist: Some(album.artists.join(", ")).filter(|artists| !artists.is_empty()),
            image_id: album.image_id,
            year,
        }))
    }

    pub fn album_details(&self, album_id: String) -> Result<AlbumDetails> {
        let id = Cuid::from(album_id);
        let (genres, bitrate) = self.db.get_album_details(&id)?;
        let artists = self
            .db
            .get_album(&id)?
            .map(|album| album.artists)
            .unwrap_or_default();
        Ok(AlbumDetails {
            artists,
            genres,
            bitrate,
        })
    }

    pub fn song_dates(&self) -> Result<Vec<SongDate>> {
        Ok(self
            .db
            .get_song_dates()?
            .into_iter()
            .map(|(id, date)| SongDate {
                id: id.to_string(),
                date,
            })
            .collect())
    }

    pub fn song_count(&self, query: Option<String>) -> Result<i64> {
        Ok(self.db.count_songs(query.as_deref())?)
    }

    pub fn albums(&self, query: String, offset: i64, limit: i64) -> Result<Vec<AlbumInfo>> {
        let albums = self.db.get_albums(&query, offset, limit)?;
        Ok(albums.into_iter().map(Into::into).collect())
    }

    pub fn album_count(&self, query: String) -> Result<u64> {
        Ok(self.db.count_albums(&query)? as u64)
    }

    pub fn album_songs(&self, album_id: String) -> Result<Vec<SongInfo>> {
        let album_id = Cuid::from(album_id);
        let album = self.db.get_album(&album_id)?.map(|album| album.title);
        let songs = self.db.get_album_songs(&album_id)?;
        Ok(songs
            .into_iter()
            .map(|song| SongInfo::from_song(song, album.clone()))
            .collect())
    }

    pub fn artists(&self, query: String, offset: i64, limit: i64) -> Result<Vec<ArtistInfo>> {
        let artists = self.db.get_artists(&query, offset, limit)?;
        Ok(artists.into_iter().map(Into::into).collect())
    }

    pub fn artist_count(&self, query: String) -> Result<u64> {
        Ok(self.db.count_artists(&query)? as u64)
    }

    pub fn artist_albums(&self, artist_id: String, appears_on: bool) -> Result<Vec<AlbumInfo>> {
        let albums = self
            .db
            .get_artist_albums(&Cuid::from(artist_id), appears_on)?;
        Ok(albums.into_iter().map(Into::into).collect())
    }

    pub fn artist_songs(&self, artist_id: String) -> Result<Vec<SongInfo>> {
        let song_ids = self.db.get_artist_song_ids(&Cuid::from(artist_id))?;
        self.songs_in_order(&song_ids)
    }

    pub fn playlists(&self, query: String, offset: i64, limit: i64) -> Result<Vec<PlaylistInfo>> {
        let playlists = self.db.get_playlists(&query, offset, limit)?;
        Ok(playlists.into_iter().map(Into::into).collect())
    }

    pub fn playlist_songs(&self, playlist_id: String) -> Result<Vec<SongInfo>> {
        let tracks = self.db.get_playlist_songs(&Cuid::from(playlist_id))?;
        Ok(tracks
            .into_iter()
            .map(|track| SongInfo::from_song(track.song, track.album_title))
            .collect())
    }

    pub fn recently_played(&self, limit: i64) -> Result<Vec<RecentInfo>> {
        Ok(self
            .db
            .get_recently_played(limit)?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub fn recently_added(&self, limit: i64) -> Result<Vec<RecentInfo>> {
        Ok(self
            .db
            .get_recently_added(limit)?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub fn library_recent(&self, limit: i64) -> Result<Vec<LibraryEntryInfo>> {
        Ok(self
            .db
            .get_library_recent(limit)?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub fn genres(&self, query: String) -> Result<Vec<GenreInfo>> {
        let covers: HashMap<Cuid, Option<String>> =
            self.db.get_genre_covers()?.into_iter().collect();
        Ok(self
            .db
            .get_genres(&query)?
            .into_iter()
            .map(|genre| {
                let image_id = covers.get(&genre.id).cloned().flatten();
                GenreInfo::new(genre, image_id)
            })
            .collect())
    }

    pub fn genre_songs(&self, genre_id: String) -> Result<Vec<SongInfo>> {
        let song_ids = self.db.get_genre_song_ids(&Cuid::from(genre_id))?;
        self.songs_in_order(&song_ids)
    }

    pub fn search(&self, query: String, limit: i64) -> Result<Vec<SearchHit>> {
        let rows = self.db.search(&query, limit)?;
        Ok(rows
            .into_iter()
            .map(|row| SearchHit {
                id: row.id.to_string(),
                name: row.name,
                image_id: row.image,
                kind: row.item_type,
            })
            .collect())
    }

    pub fn image(&self, image_id: String) -> Result<Option<Vec<u8>>> {
        if image_id.starts_with("https://") {
            return Ok(Some(crate::catalog::artwork(&image_id)?));
        }
        Ok(self.db.get_image(&image_id)?.map(|image| image.data))
    }

    pub fn queue_set(&self, song_ids: Vec<String>, start_index: u32) -> Option<SongInfo> {
        if song_ids.is_empty() {
            return None;
        }
        self.queue.clear();
        self.queue.set_current_playlist_id(None);
        self.queue.add_songs(ids(song_ids));
        if start_index > 0 {
            self.queue.set_current_index(start_index as usize);
        }
        self.queue_changed();
        self.queue_current()
    }

    pub fn queue_set_shuffled(&self, song_ids: Vec<String>) -> Option<SongInfo> {
        if song_ids.is_empty() {
            return None;
        }
        self.queue.clear();
        self.queue.set_current_playlist_id(None);
        self.queue.add_songs(ids(song_ids));
        self.queue.set_shuffle(true);
        self.queue_changed();
        self.queue_current()
    }

    pub fn queue_songs_next(&self, song_ids: Vec<String>) {
        self.queue.add_songs_next(ids(song_ids));
        self.queue_changed();
    }

    pub fn queue_songs_last(&self, song_ids: Vec<String>) {
        self.queue.add_songs(ids(song_ids));
        self.queue_changed();
    }

    pub fn queue_current(&self) -> Option<SongInfo> {
        self.queue
            .get_current_song()
            .map(|song| SongInfo::from_song(song, None))
    }

    pub fn queue_peek_next(&self) -> Option<SongInfo> {
        self.queue.peek_next().and_then(|id| self.song(id))
    }

    pub fn queue_advance_auto(&self) -> Option<SongInfo> {
        let next = self.queue.next();
        self.queue_changed();
        next.and_then(|id| self.song(id))
    }

    pub fn queue_advance_manual(&self) -> Option<SongInfo> {
        let next = self.queue.next_manual();
        self.queue_changed();
        next.and_then(|id| self.song(id))
    }

    pub fn queue_back_manual(&self) -> Option<SongInfo> {
        let previous = self.queue.previous_manual();
        self.queue_changed();
        previous.and_then(|id| self.song(id))
    }

    pub fn queue_jump(&self, index: u32) -> Option<SongInfo> {
        let song = self.queue.set_current_index_display(index as usize);
        self.queue_changed();
        song.map(|song| SongInfo::from_song(song, None))
    }

    pub fn queue_has_next(&self) -> bool {
        self.queue.has_next()
    }

    pub fn queue_has_previous(&self) -> bool {
        self.queue.has_previous()
    }

    pub fn queue_clear(&self) {
        self.queue.clear();
        self.queue.set_current_playlist_id(None);
        self.queue_changed();
    }

    pub fn queue_state(&self) -> Result<QueueSnapshot> {
        Ok(QueueSnapshot {
            items: self.songs_in_order(&self.queue.get_items())?,
            current_index: self
                .queue
                .get_current_display_index()
                .map(|index| index as u32),
            shuffle: self.queue.get_shuffle(),
            repeat: self.queue.get_repeat_mode().into(),
        })
    }

    pub fn queue_modes(&self) -> QueueModes {
        QueueModes {
            shuffle: self.queue.get_shuffle(),
            repeat: self.queue.get_repeat_mode().into(),
        }
    }

    pub fn remove_from_queue(&self, index: u32) {
        self.queue.remove_at_display(index as usize);
        self.queue_changed();
    }

    pub fn move_in_queue(&self, from: u32, to: u32) {
        self.queue.move_song_display(from as usize, to as usize);
        self.queue_changed();
    }

    pub fn set_shuffle(&self, shuffle: bool) {
        self.queue.set_shuffle(shuffle);
        self.queue_changed();
    }

    pub fn cycle_repeat(&self) {
        self.queue.cycle_repeat_mode();
        self.queue_changed();
    }

    pub fn playback_source(&self, song_id: String) -> Result<PlaybackSource> {
        let song_id = Cuid::from(song_id);
        let song = self
            .db
            .get_song(&song_id)?
            .ok_or_else(|| VleerError::Failed("this song is no longer in the library".into()))?;
        let (local, downloaded) = self.local_files(&song)?;
        let is_remote = local.is_none() && downloaded.is_none();
        Ok(PlaybackSource {
            gain: loudness::normalization_gain(song.lufs),
            is_remote,
        })
    }

    pub fn open_stream(&self, song_id: String) -> Result<Arc<crate::stream::AudioStream>> {
        let song_id = Cuid::from(song_id);
        let song = self
            .db
            .get_song(&song_id)?
            .ok_or_else(|| VleerError::Failed("this song is no longer in the library".into()))?;
        let (local, downloaded) = self.local_files(&song)?;
        let mut info = streaming::audio_info(
            &self.db,
            &song_id,
            &self.config.get().servers.stream,
            local.as_deref(),
            downloaded.as_deref(),
        );
        let origin = if local.is_some() {
            AudioOrigin::Local
        } else if downloaded.is_some() {
            AudioOrigin::Downloaded
        } else {
            AudioOrigin::Streaming
        };
        let stream = match local.or(downloaded) {
            Some(path) => DecodedStream::open_file(&path)?,
            None => DecodedStream::open_remote(
                &self.db,
                &song_id,
                &self.config.get().servers.stream,
                song.duration,
                song.lufs.is_none(),
                Some(self.notifier.clone()),
            )?,
        };
        if let Some(measured) = stream.measured_info() {
            info = measured.clone();
        }
        info.signal = Some(stream.signal());
        let info = AudioInfo {
            origin,
            quality: info.quality(),
            format: info.format,
            transcoded: info.transcoded,
        };
        Ok(Arc::new(crate::stream::AudioStream::new(stream, info)))
    }

    pub fn measure_loudness(&self, song_id: String) {
        loudness::measure_remote(
            self.db.clone(),
            Cuid::from(song_id),
            self.config.get().servers.stream.clone(),
            Some(self.notifier.clone()),
        );
    }

    pub fn log_event(&self, kind: EventKind, song_id: String, position_ms: i64) {
        let (db, notifier) = (self.db.clone(), self.notifier.clone());
        let playlist_id = self.queue.current_playlist_id();
        let event_type = kind.into();
        let is_play = matches!(kind, EventKind::Play);
        self.executor
            .spawn(async move {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0.0, |elapsed| elapsed.as_secs_f64());
                let song_id = Cuid::from(song_id);
                let stored = db.insert_event(
                    event_type,
                    &song_id,
                    playlist_id.as_ref(),
                    Some(position_ms),
                    now,
                );
                if stored.is_ok() && is_play {
                    notifier.notify(BackgroundUiEvent::HomeDataChanged);
                }
            })
            .detach();
    }

    pub fn song_favorite(&self, song_id: String) -> bool {
        self.db
            .get_song(&Cuid::from(song_id))
            .ok()
            .flatten()
            .is_some_and(|song| song.favorite)
    }

    pub fn item_state(&self, kind: ItemKind, id: String) -> ItemState {
        let id = Cuid::from(id);
        let (favorite, pinned) = match kind {
            ItemKind::Song => self
                .db
                .get_song(&id)
                .ok()
                .flatten()
                .map(|item| (item.favorite, item.pinned)),
            ItemKind::Album => self
                .db
                .get_album(&id)
                .ok()
                .flatten()
                .map(|item| (item.favorite, item.pinned)),
            ItemKind::Artist => self
                .db
                .get_artist(&id)
                .ok()
                .flatten()
                .map(|item| (item.favorite, item.pinned)),
            ItemKind::Playlist => self
                .db
                .get_playlist(&id)
                .ok()
                .flatten()
                .map(|item| (false, item.pinned)),
        }
        .unwrap_or((false, false));
        ItemState { favorite, pinned }
    }

    pub fn set_item_favorite(&self, kind: ItemKind, id: String, favorite: bool) -> Result<()> {
        let id = Cuid::from(id);
        match kind {
            ItemKind::Song => self.db.set_favorite::<Song>(&id, favorite)?,
            ItemKind::Album => self.db.set_favorite::<Album>(&id, favorite)?,
            ItemKind::Artist => self.db.set_favorite::<Artist>(&id, favorite)?,
            ItemKind::Playlist => self.db.set_favorite::<Playlist>(&id, favorite)?,
        }
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        Ok(())
    }

    pub fn set_item_pinned(&self, kind: ItemKind, id: String, pinned: bool) -> Result<()> {
        let id = Cuid::from(id);
        match kind {
            ItemKind::Song => self.db.set_pinned::<Song>(&id, pinned)?,
            ItemKind::Album => self.db.set_pinned::<Album>(&id, pinned)?,
            ItemKind::Artist => self.db.set_pinned::<Artist>(&id, pinned)?,
            ItemKind::Playlist => self.db.set_pinned::<Playlist>(&id, pinned)?,
        }
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        Ok(())
    }

    pub fn add_to_playlist(&self, playlist_id: String, song_ids: Vec<String>) -> Result<()> {
        let playlist_id = Cuid::from(playlist_id);
        for song_id in song_ids {
            self.db
                .add_playlist_song(&playlist_id, &Cuid::from(song_id))?;
        }
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        Ok(())
    }

    pub fn remove_from_playlist(&self, playlist_id: String, song_id: String) -> Result<()> {
        let song_id = Cuid::from(song_id);
        let tracks = self.db.get_playlist_songs(&Cuid::from(playlist_id))?;
        if let Some(track) = tracks.iter().find(|track| track.song.id == song_id) {
            self.db.delete_playlist_entry(&track.id)?;
        }
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        Ok(())
    }

    pub fn clear_playlist(&self, playlist_id: String) -> Result<()> {
        self.db.clear_playlist(&Cuid::from(playlist_id))?;
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        Ok(())
    }

    pub fn delete_playlist(&self, playlist_id: String) -> Result<()> {
        self.db.delete_playlist(&Cuid::from(playlist_id))?;
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        Ok(())
    }

    pub fn remove_from_library(&self, kind: ItemKind, id: String) -> Result<()> {
        let id = Cuid::from(id);
        match kind {
            ItemKind::Song => self.db.delete_song(&id)?,
            ItemKind::Album => self.db.delete_album(&id)?,
            ItemKind::Artist | ItemKind::Playlist => {}
        }
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        Ok(())
    }

    pub fn artist_by_name(&self, name: String) -> Option<ArtistInfo> {
        self.db
            .get_artist_by_name(&name)
            .ok()
            .flatten()
            .map(|artist| ArtistInfo {
                id: artist.id.to_string(),
                name: artist.name,
                image_id: artist.image_id,
            })
    }

    pub fn album_artist(&self, album_id: String) -> Option<ArtistInfo> {
        let album = self.db.get_album(&Cuid::from(album_id)).ok().flatten()?;
        let name = album.artists.first()?.clone();
        self.artist_by_name(name)
    }

    pub fn set_song_favorite(&self, song_id: String, favorite: bool) -> Result<()> {
        self.db
            .set_favorite::<Song>(&Cuid::from(song_id), favorite)?;
        self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        Ok(())
    }

    pub fn equalizer(&self) -> EqualizerInfo {
        let settings = self.config.get();
        let eq = &settings.playback.equalizer;
        EqualizerInfo {
            enabled: eq.enabled,
            frequencies: eq.frequencies.clone(),
            gains: eq.gains.clone(),
            q_values: eq.q_values.clone(),
        }
    }

    pub fn set_equalizer(
        &self,
        enabled: bool,
        frequencies: Vec<i32>,
        gains: Vec<f32>,
        q_values: Vec<f32>,
    ) {
        self.config.set(|settings| {
            let eq = &mut settings.playback.equalizer;
            eq.enabled = enabled;
            eq.frequencies = frequencies;
            eq.gains = gains;
            eq.q_values = q_values;
        });
    }
}

impl VleerCore {
    pub(crate) fn song(&self, id: Cuid) -> Option<SongInfo> {
        self.db
            .get_song(&id)
            .ok()
            .flatten()
            .map(|song| SongInfo::from_song(song, None))
    }

    fn local_files(&self, song: &Song) -> Result<(Option<PathBuf>, Option<PathBuf>)> {
        let local = song
            .file_path
            .as_deref()
            .map(PathBuf::from)
            .filter(|path| path.exists());
        let downloaded = self
            .db
            .downloaded_file(&song.id)?
            .map(|name| downloads_dir().join(name))
            .filter(|path| path.exists());
        Ok((local, downloaded))
    }

    pub(crate) fn queue_changed(&self) {
        self.notifier.notify(BackgroundUiEvent::QueueChanged);
    }

    fn songs_in_order(&self, song_ids: &[Cuid]) -> Result<Vec<SongInfo>> {
        let found: HashMap<Cuid, Song> = self
            .db
            .get_songs_by_ids(song_ids)?
            .into_iter()
            .map(|song| (song.id.clone(), song))
            .collect();
        Ok(song_ids
            .iter()
            .filter_map(|id| found.get(id).cloned())
            .map(|song| SongInfo::from_song(song, None))
            .collect())
    }

    fn start_event_pump(
        &self,
        executor: &Executor,
        mut rx: mpsc::UnboundedReceiver<BackgroundUiEvent>,
        listener: Arc<dyn CoreListener>,
    ) {
        let (db, config, queue, jobs) = (
            self.db.clone(),
            self.config.clone(),
            self.queue.clone(),
            self.jobs.clone(),
        );
        executor
            .spawn(async move {
                let mut last_pass = std::time::Instant::now();
                while let Some(event) = rx.next().await {
                    let forward: &[CoreEvent] = match event {
                        BackgroundUiEvent::HomeDataChanged => &[CoreEvent::HomeChanged],
                        BackgroundUiEvent::LibraryDataChanged => {
                            jobs.start_genre_covers(&db);
                            &[CoreEvent::LibraryChanged]
                        }
                        BackgroundUiEvent::CoversChanged => &[CoreEvent::CoversChanged],
                        BackgroundUiEvent::ServersChanged => {
                            if last_pass.elapsed() > std::time::Duration::from_secs(30) {
                                last_pass = std::time::Instant::now();
                                jobs.start(&db, false);
                            }
                            &[CoreEvent::ServersChanged]
                        }
                        BackgroundUiEvent::QueueChanged => &[CoreEvent::QueueChanged],
                        BackgroundUiEvent::ServerConfigChanged => {
                            sync::save_server_config(&mut config.clone(), &db);
                            &[]
                        }
                        BackgroundUiEvent::SongsReplaced(change) => {
                            queue.replace_songs(&change.remapped, &change.deleted);
                            &[CoreEvent::QueueChanged, CoreEvent::LibraryChanged]
                        }
                        BackgroundUiEvent::DownloadFinished => &[CoreEvent::DownloadsChanged],
                        BackgroundUiEvent::LoudnessChanged => &[CoreEvent::LoudnessChanged],
                    };
                    for event in forward {
                        listener.on_event(*event);
                    }
                }
            })
            .detach();
    }
}
