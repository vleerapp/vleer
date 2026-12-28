use vleer_core::data::models::{
    AlbumListItem, ArtistListItem, BadgeIcon, EventType, GenreListItem, LibraryEntry, Origin,
    PlaylistListItem, RecentItem, Server, ServerKind as CoreServerKind, Song, SongListItem,
    SongSort, SourceBadge as CoreSourceBadge,
};
use vleer_core::media::queue::RepeatMode as CoreRepeatMode;

#[derive(Debug, Clone, uniffi::Record)]
pub struct SongInfo {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album_id: Option<String>,
    pub album: Option<String>,
    pub duration_ms: i32,
    pub image_id: Option<String>,
}

impl From<SongListItem> for SongInfo {
    fn from(song: SongListItem) -> Self {
        Self {
            id: song.id.to_string(),
            title: song.title,
            artist: song.artist_name.unwrap_or_default(),
            album_id: song.album_id.map(|id| id.to_string()),
            album: song.album_title,
            duration_ms: song.duration,
            image_id: song.image_id,
        }
    }
}

impl SongInfo {
    pub(crate) fn from_song(song: Song, album: Option<String>) -> Self {
        Self {
            id: song.id.to_string(),
            title: song.title,
            artist: song.artists.join(", "),
            album_id: song.album_id.map(|id| id.to_string()),
            album,
            duration_ms: song.duration,
            image_id: song.image_id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ItemKind {
    Song,
    Album,
    Artist,
    Playlist,
}

#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct ItemState {
    pub favorite: bool,
    pub pinned: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AlbumDetails {
    pub artists: Vec<String>,
    pub genres: Vec<String>,
    pub bitrate: Option<i32>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SongDate {
    pub id: String,
    pub date: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AlbumInfo {
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub image_id: Option<String>,
    pub year: Option<String>,
}

impl From<AlbumListItem> for AlbumInfo {
    fn from(album: AlbumListItem) -> Self {
        Self {
            id: album.id.to_string(),
            title: album.title,
            artist: album.artist_name,
            image_id: album.image_id,
            year: album.year,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ArtistInfo {
    pub id: String,
    pub name: String,
    pub image_id: Option<String>,
}

impl From<ArtistListItem> for ArtistInfo {
    fn from(artist: ArtistListItem) -> Self {
        Self {
            id: artist.id.to_string(),
            name: artist.name,
            image_id: artist.image_id,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PlaylistInfo {
    pub id: String,
    pub name: String,
    pub image_id: Option<String>,
    pub song_count: i64,
}

impl From<PlaylistListItem> for PlaylistInfo {
    fn from(playlist: PlaylistListItem) -> Self {
        Self {
            id: playlist.id.to_string(),
            name: playlist.name,
            image_id: playlist.image_id,
            song_count: playlist.song_count,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SearchHit {
    pub id: String,
    pub name: String,
    pub image_id: Option<String>,

    pub kind: String,
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum SongOrder {
    Default,
    Title,
    Album,
    Duration,
    Genre,
}

impl From<SongOrder> for SongSort {
    fn from(order: SongOrder) -> Self {
        match order {
            SongOrder::Default => SongSort::Default,
            SongOrder::Title => SongSort::Title,
            SongOrder::Album => SongSort::Album,
            SongOrder::Duration => SongSort::Duration,
            SongOrder::Genre => SongSort::Genre,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

impl From<CoreRepeatMode> for RepeatMode {
    fn from(mode: CoreRepeatMode) -> Self {
        match mode {
            CoreRepeatMode::Off => RepeatMode::Off,
            CoreRepeatMode::All => RepeatMode::All,
            CoreRepeatMode::One => RepeatMode::One,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AudioOrigin {
    Local,
    Downloaded,
    Streaming,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AudioInfo {
    pub origin: AudioOrigin,
    pub format: Option<String>,
    pub quality: Option<String>,
    pub transcoded: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PlaybackSource {
    pub gain: f32,
    pub is_remote: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum EventKind {
    Play,
    Stop,
    Pause,
    Resume,
    Seek,
}

impl From<EventKind> for EventType {
    fn from(kind: EventKind) -> Self {
        match kind {
            EventKind::Play => EventType::Play,
            EventKind::Stop => EventType::Stop,
            EventKind::Pause => EventType::Pause,
            EventKind::Resume => EventType::Resume,
            EventKind::Seek => EventType::Seek,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct EqualizerInfo {
    pub enabled: bool,
    pub frequencies: Vec<i32>,
    pub gains: Vec<f32>,
    pub q_values: Vec<f32>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct QueueSnapshot {
    pub items: Vec<SongInfo>,

    pub current_index: Option<u32>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ServerKind {
    Subsonic,
    Apple,
}

impl From<CoreServerKind> for ServerKind {
    fn from(kind: CoreServerKind) -> Self {
        match kind {
            CoreServerKind::Subsonic => ServerKind::Subsonic,
            CoreServerKind::Apple => ServerKind::Apple,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SourceBadge {
    pub icon: String,
    pub name: String,
    pub color: Option<u32>,
}

impl From<CoreSourceBadge> for SourceBadge {
    fn from(badge: CoreSourceBadge) -> Self {
        let icon = match badge.icon {
            BadgeIcon::Local => "local",
            BadgeIcon::Remote => "remote",
            BadgeIcon::Apple => "apple",
            BadgeIcon::Downloaded => "downloaded",
            BadgeIcon::Unavailable => "warning",
        };
        Self {
            icon: icon.to_string(),
            name: badge.name,
            color: badge.color,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct SourceBadges {
    pub badges: Vec<SourceBadge>,
    pub label: String,
}

impl From<Origin> for SourceBadges {
    fn from(origin: Origin) -> Self {
        let badges: Vec<SourceBadge> = origin.badges().into_iter().map(Into::into).collect();
        let label = if badges.is_empty() {
            String::new()
        } else {
            origin.describe()
        };
        Self { badges, label }
    }
}

#[uniffi::export]
pub fn local_badge() -> SourceBadge {
    CoreSourceBadge::local().into()
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ServerInfo {
    pub id: String,
    pub kind: ServerKind,
    pub name: String,
    pub url: String,
    pub username: Option<String>,
    pub song_count: i64,
    pub last_synced: Option<String>,
    pub auth: String,
    pub scrobbles: bool,
    pub badge: SourceBadge,
}

impl ServerInfo {
    pub(crate) fn new(server: Server, badge: SourceBadge) -> Self {
        Self {
            badge,
            id: server.id.to_string(),
            kind: server.kind.into(),
            name: server.name,
            url: server.url,
            username: server.username,
            song_count: server.song_count,
            last_synced: server.last_synced,
            auth: server.auth,
            scrobbles: server.scrobbles,
        }
    }
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum ConnectState {
    Idle,
    Connecting,
    Connected,
    Failed {
        message: String,
        needs_plain_password: bool,
    },
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct RecentInfo {
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub image_id: Option<String>,
    pub year: Option<String>,
    pub is_album: bool,
}

impl From<RecentItem> for RecentInfo {
    fn from(item: RecentItem) -> Self {
        match item {
            RecentItem::Song {
                id,
                title,
                artist_name,
                image_id,
            } => Self {
                id: id.to_string(),
                title,
                artist: artist_name,
                image_id,
                year: None,
                is_album: false,
            },
            RecentItem::Album {
                id,
                title,
                artist_name,
                year,
                image_id,
            } => Self {
                id: id.to_string(),
                title,
                artist: artist_name,
                image_id,
                year,
                is_album: true,
            },
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct GenreInfo {
    pub id: String,
    pub name: String,
    pub image_id: Option<String>,
    pub song_count: u64,
}

impl GenreInfo {
    pub(crate) fn new(genre: GenreListItem, image_id: Option<String>) -> Self {
        Self {
            id: genre.id.to_string(),
            name: genre.name,
            image_id,
            song_count: genre.song_count as u64,
        }
    }
}

#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct QueueModes {
    pub shuffle: bool,
    pub repeat: RepeatMode,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LibraryEntryInfo {
    pub kind: String,
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub image_id: Option<String>,
}

impl From<LibraryEntry> for LibraryEntryInfo {
    fn from(entry: LibraryEntry) -> Self {
        Self {
            kind: entry.kind,
            id: entry.id.to_string(),
            title: entry.title,
            subtitle: entry.subtitle,
            image_id: entry.image_id,
        }
    }
}
