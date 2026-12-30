use anyhow::{Context, bail};
use std::collections::{HashMap, HashSet};
use url::Url;
use vleer_core::data::catalog::{self, ArtistPage, Catalog, HELD_PREFIX, Item, Track};
use vleer_core::data::db::title_letters;
use vleer_core::data::models::{Cuid, ItemKind as CoreItemKind};
use vleer_core::data::streaming::{APPLE_PLAYABLE, APPLE_UNAVAILABLE};
use vleer_core::events::BackgroundUiEvent;

use crate::core::{Result, VleerCore};
use crate::error::VleerError;
use crate::types::{AlbumInfo, ArtistInfo, ItemKind, PlaylistInfo, SongInfo, SourceBadges};

const LIBRARY_MATCHES: i64 = 80;
const OWNED_SONGS: usize = 8;
const REMOTE_SONGS: usize = 10;
const SEARCH_ARTISTS: usize = 6;
const SEARCH_ALBUMS: usize = 12;
const SEARCH_PLAYLISTS: usize = 6;

#[derive(Debug, Clone, uniffi::Record)]
pub struct CatalogSource {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct CatalogItem {
    pub kind: ItemKind,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub artwork: Option<String>,
    pub duration_ms: u32,
    pub track_count: Option<u32>,
    pub year: Option<String>,
    pub genres: Vec<String>,
    pub isrc: Option<String>,
    pub credit: String,
    pub artists: Vec<CatalogCredit>,
    pub album: Option<String>,
    pub album_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Suggest {
    More,
    Less,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct Suggestion {
    pub available: bool,
    pub current: Option<Suggest>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct CatalogCredit {
    pub id: String,
    pub name: String,
    pub artwork: Option<String>,
}

impl From<Item> for CatalogCredit {
    fn from(item: Item) -> Self {
        Self {
            id: item.id,
            name: item.title,
            artwork: item.artwork.filter(|url| is_artwork_url(url)),
        }
    }
}

impl From<CatalogCredit> for Item {
    fn from(credit: CatalogCredit) -> Self {
        Self {
            artwork: credit.artwork,
            ..Item::new(CoreItemKind::Artist, credit.id, credit.name)
        }
    }
}

impl From<Item> for CatalogItem {
    fn from(item: Item) -> Self {
        let artists: Vec<CatalogCredit> = item.artists.iter().cloned().map(Into::into).collect();
        let credit = if artists.is_empty() {
            item.artist.clone()
        } else {
            artists
                .iter()
                .map(|artist| artist.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        Self {
            credit,
            artists,
            kind: match item.kind {
                CoreItemKind::Song => ItemKind::Song,
                CoreItemKind::Album => ItemKind::Album,
                CoreItemKind::Artist => ItemKind::Artist,
                CoreItemKind::Playlist => ItemKind::Playlist,
            },
            year: item.year().map(str::to_string),
            id: item.id,
            title: item.title,
            artist: item.artist,
            album: item.album,
            album_id: item.album_id,
            artwork: item.artwork.filter(|url| is_artwork_url(url)),
            duration_ms: item.duration_ms,
            track_count: item.track_count,
            genres: item.genres,
            isrc: item.isrc,
        }
    }
}

impl From<CatalogItem> for Item {
    fn from(item: CatalogItem) -> Self {
        let kind = match item.kind {
            ItemKind::Song => CoreItemKind::Song,
            ItemKind::Album => CoreItemKind::Album,
            ItemKind::Artist => CoreItemKind::Artist,
            ItemKind::Playlist => CoreItemKind::Playlist,
        };
        Self {
            artist: item.artist,
            album: item.album,
            album_id: item.album_id,
            artwork: item.artwork,
            duration_ms: item.duration_ms,
            track_count: item.track_count,
            genres: item.genres,
            isrc: item.isrc,
            artists: item.artists.into_iter().map(Into::into).collect(),
            ..Item::new(kind, item.id, item.title)
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct CatalogShelf {
    pub title: String,
    pub items: Vec<CatalogItem>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct CatalogRow {
    pub item: CatalogItem,
    pub song: Option<SongInfo>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct CatalogArtistPage {
    pub artwork: Option<String>,
    pub releases: Vec<CatalogItem>,
    pub top_songs: Vec<CatalogItem>,
    pub appears_on: Vec<CatalogItem>,
    pub similar: Vec<CatalogItem>,
}

impl From<ArtistPage> for CatalogArtistPage {
    fn from(page: ArtistPage) -> Self {
        Self {
            artwork: page.artwork.filter(|url| is_artwork_url(url)),
            releases: items(page.releases),
            top_songs: items(page.top_songs),
            appears_on: items(page.appears_on),
            similar: items(page.similar),
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct CatalogAlbumPage {
    pub album: CatalogItem,
    pub tracks: Vec<CatalogItem>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ArtistRelease {
    pub key: String,
    pub title: String,
    pub year: Option<String>,
    pub album: Option<AlbumInfo>,
    pub catalog: Option<CatalogItem>,
    pub songs: Vec<SongInfo>,
    pub badges: SourceBadges,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ArtistReleases {
    pub discography: Vec<ArtistRelease>,
    pub appears_on: Vec<ArtistRelease>,
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum AlbumTrack {
    Owned { song: SongInfo, on_apple: bool },
    Missing { item: CatalogItem },
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum SearchEntry {
    Artist { artist: ArtistInfo },
    Album { album: AlbumInfo },
    Playlist { playlist: PlaylistInfo },
    Catalog { item: CatalogItem },
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SearchPage {
    pub artists: Vec<SearchEntry>,
    pub songs: Vec<AlbumTrack>,
    pub albums: Vec<SearchEntry>,
    pub playlists: Vec<SearchEntry>,
    pub top: Vec<SearchPick>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct SearchPick {
    pub kind: ItemKind,
    pub index: u32,
}

impl SearchEntry {
    fn names(&self) -> (&str, &str) {
        match self {
            SearchEntry::Artist { artist } => (&artist.name, ""),
            SearchEntry::Album { album } => {
                (&album.title, album.artist.as_deref().unwrap_or_default())
            }
            SearchEntry::Playlist { playlist } => (&playlist.name, ""),
            SearchEntry::Catalog { item } => (&item.title, &item.credit),
        }
    }
}

impl AlbumTrack {
    fn names(&self) -> (&str, &str) {
        match self {
            AlbumTrack::Owned { song, .. } => (&song.title, &song.artist),
            AlbumTrack::Missing { item } => (&item.title, &item.credit),
        }
    }
}

fn most_relevant(query: &str, lists: [(ItemKind, Vec<(&str, &str)>); 4]) -> Vec<SearchPick> {
    let words: Vec<String> = query.split_whitespace().map(title_letters).collect();
    let whole = words.concat();
    let mut ranked = Vec::new();
    for (order, (kind, entries)) in lists.into_iter().enumerate() {
        for (index, (name, context)) in entries.into_iter().enumerate() {
            let name = title_letters(name);
            let tier = if kind == ItemKind::Artist && index == 0 && name == whole {
                0
            } else if name.starts_with(&whole) {
                1
            } else {
                let all = format!("{name}{}", title_letters(context));
                if words.iter().all(|word| all.contains(word.as_str())) {
                    2
                } else {
                    3
                }
            };
            let pick = SearchPick {
                kind,
                index: index as u32,
            };
            ranked.push(((tier, index, order), pick));
        }
    }
    ranked.sort_by_key(|(key, _)| *key);
    ranked.into_iter().map(|(_, pick)| pick).collect()
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum LibraryPage {
    Album { album: AlbumInfo },
    Artist { artist: ArtistInfo },
}

fn newest_first(releases: &mut [ArtistRelease]) {
    releases.sort_by(|a, b| {
        (a.album.is_none() && a.catalog.is_none())
            .cmp(&(b.album.is_none() && b.catalog.is_none()))
            .then_with(|| b.year.cmp(&a.year))
    });
}

fn is_artwork_url(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.port().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed
            .host_str()
            .is_some_and(|host| host.ends_with(".mzstatic.com"))
}

pub(crate) fn artwork(url: &str) -> anyhow::Result<Vec<u8>> {
    if !is_artwork_url(url) {
        bail!("not a cover url");
    }
    vleer_core::data::images::cached_artwork(url).context("cover download failed")
}

fn items(found: Vec<Item>) -> Vec<CatalogItem> {
    found.into_iter().map(Into::into).collect()
}

#[uniffi::export]
pub fn catalog_credits(item: CatalogItem, tracks: Vec<CatalogItem>) -> Vec<CatalogCredit> {
    if item.artist.is_empty() && item.artists.is_empty() {
        return Vec::new();
    }
    let tracks: Vec<Item> = tracks.into_iter().map(Into::into).collect();
    Item::from(item)
        .credits(&tracks)
        .into_iter()
        .map(Into::into)
        .collect()
}

impl VleerCore {
    fn ask<T>(&self, send: impl FnOnce(&dyn Catalog) -> anyhow::Result<T>) -> anyhow::Result<T> {
        let server = catalog::source(&self.db)?.context("the source was removed")?;
        catalog::request(&self.db, &server, send)
    }

    fn matches(&self, found: &[CatalogItem]) -> Result<Vec<Option<Cuid>>> {
        let keys: Vec<Item> = found.iter().cloned().map(Into::into).collect();
        Ok(catalog::library_matches(&self.db, &keys)?)
    }

    fn owned_entry(&self, kind: ItemKind, id: &Cuid) -> Result<Option<(SearchEntry, String)>> {
        Ok(match kind {
            ItemKind::Album => self.album_info(id.to_string())?.map(|album| {
                let artist = album.artist.as_deref().unwrap_or_default();
                let text = format!("{} {artist}", album.title);
                (SearchEntry::Album { album }, text)
            }),
            ItemKind::Artist => self.db.get_artist(id)?.map(|artist| {
                let text = artist.name.clone();
                let artist = ArtistInfo {
                    id: artist.id.to_string(),
                    name: artist.name,
                    image_id: artist.image_id,
                };
                (SearchEntry::Artist { artist }, text)
            }),
            ItemKind::Playlist => self.playlist_info(id.to_string())?.map(|playlist| {
                let text = playlist.name.clone();
                (SearchEntry::Playlist { playlist }, text)
            }),
            ItemKind::Song => None,
        })
    }

    fn owned_releases(&self, artist_id: &Cuid, appears_on: bool) -> Result<Vec<ArtistRelease>> {
        self.db
            .get_artist_albums(artist_id, appears_on)?
            .into_iter()
            .map(|album| {
                let badges = self.source_badges(ItemKind::Album, album.id.to_string(), false);
                let album = AlbumInfo::from(album);
                Ok(ArtistRelease {
                    badges,
                    key: album.id.clone(),
                    title: album.title.clone(),
                    year: album
                        .year
                        .as_ref()
                        .map(|year| year.chars().take(4).collect::<String>())
                        .filter(|year| !year.is_empty()),
                    songs: self.album_songs(album.id.clone())?,
                    album: Some(album),
                    catalog: None,
                })
            })
            .collect()
    }

    fn add_missing(
        &self,
        artist_id: &Cuid,
        releases: &mut Vec<ArtistRelease>,
        found: Vec<CatalogItem>,
    ) -> Result<()> {
        let keys: Vec<Item> = found.iter().cloned().map(Into::into).collect();
        for release in releases.iter_mut() {
            if let Some(album) = &release.album
                && keys
                    .iter()
                    .any(|item| catalog::same_release(&item.title, &release.title))
            {
                release.badges = self.source_badges(ItemKind::Album, album.id.clone(), true);
            }
        }
        let singles: HashMap<String, Cuid> = catalog::library_singles(&self.db, &keys)?
            .into_iter()
            .zip(&keys)
            .filter_map(|(song, item)| Some((item.id.clone(), song?)))
            .collect();
        let missing: HashSet<String> = catalog::missing_releases(&self.db, artist_id, &keys)?
            .into_iter()
            .map(|item| item.id)
            .collect();
        releases.extend(
            found
                .into_iter()
                .filter(|item| missing.contains(&item.id))
                .map(|item| ArtistRelease {
                    badges: match singles.get(&item.id) {
                        Some(song) => self.source_badges(ItemKind::Song, song.to_string(), true),
                        None => self.catalog_badges(),
                    },
                    key: format!("catalog:{}", item.id),
                    title: item.title.clone(),
                    year: item.year.clone(),
                    album: None,
                    songs: Vec::new(),
                    catalog: Some(item),
                }),
        );
        newest_first(releases);
        Ok(())
    }
}

#[uniffi::export]
impl VleerCore {
    pub fn catalog_source(&self) -> Result<Option<CatalogSource>> {
        Ok(catalog::source(&self.db)?.map(|server| CatalogSource {
            id: server.id.to_string(),
            name: server.name,
        }))
    }

    pub fn catalog_shelves(&self) -> Result<Vec<CatalogShelf>> {
        Ok(self
            .ask(|catalog| catalog.shelves())?
            .into_iter()
            .map(|shelf| CatalogShelf {
                title: shelf.title,
                items: items(shelf.items),
            })
            .collect())
    }

    pub fn save_catalog_song(&self, catalog_id: String) -> Result<String> {
        let saved = catalog::source(&self.db)
            .and_then(|server| server.context("the source was removed"))
            .and_then(|server| catalog::save_song(&self.db, &server, &catalog_id));
        match saved {
            Ok(id) => {
                self.notifier.notify(BackgroundUiEvent::LibraryDataChanged);
                Ok(id.to_string())
            }
            Err(e) => {
                self.sync.report_save_failure(&e);
                Err(e.into())
            }
        }
    }

    pub fn catalog_song_album(&self, item: CatalogItem) -> Result<Option<CatalogItem>> {
        let song = Item::from(item);
        let Some(album) = song.album_page() else {
            return Ok(None);
        };
        if !album.id.is_empty() {
            return Ok(Some(album.into()));
        }
        let isrcs: Vec<String> = song.isrc.into_iter().collect();
        Ok(self
            .ask(|catalog| catalog.find_album(&album.title, &album.artist, &isrcs))?
            .map(Into::into))
    }

    pub fn suggestion(&self, song_id: String) -> Suggestion {
        let id = Cuid::from(song_id);
        let favorite = self
            .db
            .get_song(&id)
            .ok()
            .flatten()
            .is_some_and(|song| song.favorite);
        let on_apple =
            id.as_str().starts_with(HELD_PREFIX) || catalog::is_apple_song(&self.db, &id);
        Suggestion {
            available: on_apple && !favorite,
            current: catalog::suggested(&id).map(|suggest| match suggest {
                catalog::Suggest::More => Suggest::More,
                catalog::Suggest::Less => Suggest::Less,
            }),
        }
    }

    pub fn suggest(&self, song_id: String, wanted: Option<Suggest>) {
        let wanted = wanted.map(|wanted| match wanted {
            Suggest::More => catalog::Suggest::More,
            Suggest::Less => catalog::Suggest::Less,
        });
        self.sync.suggest(&self.db, &Cuid::from(song_id), wanted);
    }

    pub fn catalog_search(&self, query: String) -> Result<Vec<CatalogItem>> {
        Ok(items(self.ask(|catalog| catalog.search(&query))?))
    }

    pub fn search_page(&self, query: String, found: Vec<CatalogItem>) -> Result<SearchPage> {
        let words: Vec<String> = query.split_whitespace().map(title_letters).collect();
        let sourced = catalog::source(&self.db)?.is_some();
        let fits = |text: &str| {
            let text = title_letters(text);
            !sourced || words.iter().all(|word| text.contains(word.as_str()))
        };
        let mut owned: [Vec<SearchEntry>; 4] = Default::default();
        let mut remote: [Vec<SearchEntry>; 4] = Default::default();
        let mut listed = HashSet::new();
        let mut song_ids = Vec::new();
        let rows = if words.is_empty() {
            Vec::new()
        } else {
            self.db.search(&query, LIBRARY_MATCHES)?
        };
        for row in rows {
            let kind = match row.item_type.as_str() {
                "Song" => {
                    song_ids.push(row.id);
                    continue;
                }
                "Album" => ItemKind::Album,
                "Artist" => ItemKind::Artist,
                "Playlist" => ItemKind::Playlist,
                _ => continue,
            };
            if let Some((entry, text)) = self.owned_entry(kind, &row.id)?
                && fits(&text)
            {
                listed.insert(row.id);
                owned[kind as usize].push(entry);
            }
        }

        let mut by_id: HashMap<Cuid, _> = self
            .db
            .get_songs_by_ids(&song_ids)?
            .into_iter()
            .map(|song| (song.id.clone(), song))
            .collect();
        let mut songs: Vec<SongInfo> = song_ids
            .iter()
            .filter_map(|id| by_id.remove(id))
            .filter(|song| fits(&format!("{} {}", song.title, song.artists.join(" "))))
            .take(if sourced {
                OWNED_SONGS
            } else {
                LIBRARY_MATCHES as usize
            })
            .map(|song| SongInfo::from_song(song, None))
            .collect();

        let matches = self.matches(&found)?;
        let mut unowned_songs = Vec::new();
        for (item, id) in found.into_iter().zip(matches) {
            let kind = item.kind;
            match (kind, id) {
                (ItemKind::Song, Some(id)) => {
                    let known = id.to_string();
                    if !songs.iter().any(|song| song.id == known) {
                        songs.extend(self.song(id));
                    }
                }
                (ItemKind::Song, None) => unowned_songs.push(item),
                (ItemKind::Album | ItemKind::Artist, Some(id)) => {
                    if listed.insert(id.clone())
                        && let Some((entry, _)) = self.owned_entry(kind, &id)?
                    {
                        owned[kind as usize].push(entry);
                    }
                }
                _ => remote[kind as usize].push(SearchEntry::Catalog { item }),
            }
        }

        let recording = |title: &str, artist: &str, millis: i64| {
            (title_letters(title), title_letters(artist), millis / 1000)
        };
        let mut seen: HashSet<_> = songs
            .iter()
            .map(|song| recording(&song.title, &song.artist, song.duration_ms.into()))
            .collect();
        let unowned_songs = unowned_songs
            .into_iter()
            .filter(|item| {
                seen.insert(recording(
                    &item.title,
                    &item.credit,
                    item.duration_ms.into(),
                ))
            })
            .take(REMOTE_SONGS)
            .map(|item| AlbumTrack::Missing { item });
        let songs: Vec<AlbumTrack> = songs
            .into_iter()
            .map(|song| AlbumTrack::Owned {
                song,
                on_apple: false,
            })
            .chain(unowned_songs)
            .collect();

        let mut cards = |kind: ItemKind, limit: usize| -> Vec<SearchEntry> {
            std::mem::take(&mut owned[kind as usize])
                .into_iter()
                .chain(std::mem::take(&mut remote[kind as usize]))
                .take(if sourced { limit } else { usize::MAX })
                .collect()
        };
        let artists = cards(ItemKind::Artist, SEARCH_ARTISTS);
        let albums = cards(ItemKind::Album, SEARCH_ALBUMS);
        let playlists = cards(ItemKind::Playlist, SEARCH_PLAYLISTS);
        let top = most_relevant(
            &query,
            [
                (
                    ItemKind::Song,
                    songs.iter().map(AlbumTrack::names).collect(),
                ),
                (
                    ItemKind::Artist,
                    artists.iter().map(SearchEntry::names).collect(),
                ),
                (
                    ItemKind::Album,
                    albums.iter().map(SearchEntry::names).collect(),
                ),
                (
                    ItemKind::Playlist,
                    playlists.iter().map(SearchEntry::names).collect(),
                ),
            ],
        );
        Ok(SearchPage {
            artists,
            songs,
            albums,
            playlists,
            top,
        })
    }

    pub fn catalog_tracks(&self, kind: ItemKind, id: String) -> Result<Vec<CatalogItem>> {
        let kind = match kind {
            ItemKind::Album => CoreItemKind::Album,
            ItemKind::Playlist => CoreItemKind::Playlist,
            ItemKind::Song | ItemKind::Artist => {
                return Err(VleerError::Failed(
                    "only albums and playlists have tracks".into(),
                ));
            }
        };
        Ok(items(self.ask(|catalog| catalog.tracks(kind, &id))?))
    }

    pub fn catalog_artist(&self, artist_id: String) -> Result<CatalogArtistPage> {
        Ok(self.ask(|catalog| catalog.artist(&artist_id))?.into())
    }

    pub fn catalog_library_artist(&self, artist_id: String) -> Result<Option<CatalogArtistPage>> {
        Ok(catalog::artist_page(&self.db, &Cuid::from(artist_id))?.map(Into::into))
    }

    pub fn catalog_library_album(&self, album_id: String) -> Result<Option<CatalogAlbumPage>> {
        Ok(
            catalog::album_page(&self.db, &Cuid::from(album_id))?.map(|(album, tracks)| {
                CatalogAlbumPage {
                    album: album.into(),
                    tracks: items(tracks),
                }
            }),
        )
    }

    pub fn catalog_fill_album(
        &self,
        album_id: String,
        tracks: Vec<CatalogItem>,
    ) -> Result<Vec<AlbumTrack>> {
        let tracks: Vec<Item> = tracks.into_iter().map(Into::into).collect();
        Ok(
            catalog::fill_album(&self.db, &Cuid::from(album_id), &tracks)?
                .into_iter()
                .map(|track| match track {
                    Track::Owned { song, on_apple } => AlbumTrack::Owned {
                        song: SongInfo::from_song(*song, None),
                        on_apple,
                    },
                    Track::Catalog(item) => AlbumTrack::Missing {
                        item: (*item).into(),
                    },
                })
                .collect(),
        )
    }

    pub fn artist_releases(
        &self,
        artist_id: String,
        page: Option<CatalogArtistPage>,
    ) -> Result<ArtistReleases> {
        let id = Cuid::from(artist_id.clone());
        let mut discography = self.owned_releases(&id, false)?;
        let loose: Vec<SongInfo> = self
            .artist_songs(artist_id)?
            .into_iter()
            .filter(|song| song.album_id.is_none())
            .collect();
        if !loose.is_empty() {
            discography.push(ArtistRelease {
                badges: self.source_badges(ItemKind::Song, loose[0].id.clone(), false),
                key: "loose".to_string(),
                title: "Other Songs".to_string(),
                year: None,
                album: None,
                catalog: None,
                songs: loose,
            });
        }
        let mut appears_on = self.owned_releases(&id, true)?;
        if let Some(page) = page {
            self.add_missing(&id, &mut discography, page.releases)?;
            self.add_missing(&id, &mut appears_on, page.appears_on)?;
        }
        Ok(ArtistReleases {
            discography,
            appears_on,
        })
    }

    pub fn catalog_artist_named(&self, name: String) -> Result<Option<CatalogItem>> {
        Ok(catalog::artist_named(&self.db, &name)?.map(Into::into))
    }

    pub fn catalog_owned(&self, item: CatalogItem) -> Result<Option<LibraryPage>> {
        let kind = item.kind;
        if !matches!(kind, ItemKind::Album | ItemKind::Artist) {
            return Ok(None);
        }
        let Some(id) = self.matches(&[item])?.into_iter().next().flatten() else {
            return Ok(None);
        };
        if kind == ItemKind::Album {
            return Ok(self
                .album_info(id.to_string())?
                .map(|album| LibraryPage::Album { album }));
        }
        Ok(self.db.get_artist(&id)?.map(|artist| LibraryPage::Artist {
            artist: ArtistInfo {
                id: artist.id.to_string(),
                name: artist.name,
                image_id: artist.image_id,
            },
        }))
    }

    pub fn catalog_rows(&self, found: Vec<CatalogItem>) -> Result<Vec<CatalogRow>> {
        let matches = self.matches(&found)?;
        let ids: Vec<Cuid> = matches.iter().flatten().cloned().collect();
        let songs = self.db.get_songs_by_ids(&ids)?;
        Ok(found
            .into_iter()
            .zip(matches)
            .map(|(item, id)| CatalogRow {
                song: id
                    .and_then(|id| songs.iter().find(|song| song.id == id))
                    .map(|song| SongInfo::from_song(song.clone(), None)),
                item,
            })
            .collect())
    }

    pub fn catalog_songs(&self, items: Vec<CatalogItem>) -> Result<Vec<Option<SongInfo>>> {
        let items: Vec<Item> = items.into_iter().map(Into::into).collect();
        let ids: Vec<Option<Cuid>> = catalog::library_matches(&self.db, &items)?
            .into_iter()
            .zip(&items)
            .map(|(owned, item)| {
                owned.or_else(|| APPLE_PLAYABLE.then(|| catalog::hold(&self.db, item)))
            })
            .collect();
        let found: Vec<Cuid> = ids.iter().flatten().cloned().collect();
        let songs = self.db.get_songs_by_ids(&found)?;
        Ok(ids
            .into_iter()
            .map(|id| {
                let id = id?;
                let song = songs.iter().find(|song| song.id == id)?;
                Some(SongInfo::from_song(song.clone(), None))
            })
            .collect())
    }

    pub fn catalog_playable(&self, item: CatalogItem) -> Result<Vec<SongInfo>> {
        let kind = item.kind;
        let item: Item = item.into();
        let station = item.is_station().then(|| item.id.clone());
        let owned = if station.is_some() {
            None
        } else {
            catalog::library_matches(&self.db, std::slice::from_ref(&item))?
                .into_iter()
                .next()
                .flatten()
        };
        if let Some(id) = owned {
            let id = id.to_string();
            return match kind {
                ItemKind::Song => Ok(self.song(Cuid::from(id)).into_iter().collect()),
                ItemKind::Album => self.album_songs(id),
                ItemKind::Artist => self.artist_songs(id),
                ItemKind::Playlist => self.playlist_songs(id),
            };
        }
        if !APPLE_PLAYABLE {
            return Ok(Vec::new());
        }
        let songs = match kind {
            ItemKind::Song => vec![item],
            ItemKind::Artist => self.ask(|catalog| catalog.artist(&item.id))?.top_songs,
            ItemKind::Album | ItemKind::Playlist => {
                self.ask(|catalog| catalog.tracks(item.kind, &item.id))?
            }
        };
        let songs = songs.into_iter().map(Into::into).collect();
        let mut songs: Vec<SongInfo> = self.catalog_songs(songs)?.into_iter().flatten().collect();
        if let Some(station) = station {
            let ids = songs
                .iter()
                .map(|song| Cuid::from(song.id.clone()))
                .collect();
            self.queue.prime_station(station, ids);
            songs.truncate(1);
        }
        Ok(songs)
    }

    pub fn unavailable_message(&self) -> String {
        format!("Could not play this song: {APPLE_UNAVAILABLE}")
    }

    pub fn is_unavailable(&self, error: String) -> bool {
        error.contains(APPLE_UNAVAILABLE)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ArtistRelease, CatalogItem, SearchPick, is_artwork_url, most_relevant, newest_first,
    };
    use crate::types::{ItemKind, SourceBadges};

    #[test]
    fn search_top_mixes_kinds_by_relevance() {
        let pick = |kind, index| SearchPick { kind, index };
        let top = most_relevant(
            "drake",
            [
                (
                    ItemKind::Song,
                    vec![("Hello", "Drake"), ("Drake", "Someone")],
                ),
                (ItemKind::Artist, vec![("Drake", "")]),
                (ItemKind::Album, vec![("Views", "Drake")]),
                (ItemKind::Playlist, vec![("Drake Essentials", "")]),
            ],
        );
        assert_eq!(
            top,
            vec![
                pick(ItemKind::Artist, 0),
                pick(ItemKind::Playlist, 0),
                pick(ItemKind::Song, 1),
                pick(ItemKind::Song, 0),
                pick(ItemKind::Album, 0),
            ]
        );
    }

    #[test]
    fn releases_are_newest_first_with_loose_songs_last() {
        let release = |key: &str, year: Option<&str>, catalog: bool| ArtistRelease {
            badges: SourceBadges::default(),
            key: key.to_string(),
            title: key.to_string(),
            year: year.map(str::to_string),
            album: None,
            catalog: catalog.then(|| CatalogItem {
                kind: ItemKind::Album,
                id: key.to_string(),
                title: key.to_string(),
                artist: String::new(),
                artwork: None,
                duration_ms: 0,
                track_count: None,
                year: None,
                genres: Vec::new(),
                isrc: None,
                credit: String::new(),
                artists: Vec::new(),
                album: None,
                album_id: None,
            }),
            songs: Vec::new(),
        };
        let mut releases = vec![
            release("loose", None, false),
            release("undated", None, true),
            release("old", Some("1999"), true),
            release("new", Some("2024"), true),
        ];

        newest_first(&mut releases);

        let keys: Vec<&str> = releases
            .iter()
            .map(|release| release.key.as_str())
            .collect();
        assert_eq!(keys, ["new", "old", "undated", "loose"]);
    }

    #[test]
    fn only_apple_artwork_hosts_are_loaded() {
        assert!(is_artwork_url(
            "https://is1-ssl.mzstatic.com/image/thumb/a/600x600bb.jpg"
        ));
        for other in [
            "http://is1-ssl.mzstatic.com/a.jpg",
            "https://example.com/a.jpg",
            "https://mzstatic.com.evil.example/a.jpg",
            "https://user@is1-ssl.mzstatic.com/a.jpg",
            "https://is1-ssl.mzstatic.com:8443/a.jpg",
            "not a url",
        ] {
            assert!(!is_artwork_url(other), "{other}");
        }
    }
}
