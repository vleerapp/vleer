use super::{AppleError, Artwork, Session, artwork, count, genres, list, segment, text, texts};
use anyhow::{Result, bail};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use tracing::warn;
use vleer_db::db::{release_name, title_letters};
use vleer_db::models::{
    ArtistPage, Catalog, CatalogLyrics, Item, ItemKind, RemoteSong, Shelf as SourceShelf,
};

const ARTWORK_SIZE: u32 = 600;
const SEARCH_LIMIT: usize = 25;
const RECOMMENDATION_LIMIT: usize = 10;
const CHART_LIMIT: usize = 20;

const MAX_SEARCH_LIMIT: usize = 25;
const RELEASE_PAGES: usize = 3;
const ISRC_LIMIT: usize = 20;
const NAMESAKE_LIMIT: usize = 3;
const STATION_BATCHES: usize = 3;
const STATION_PREFIX: &str = "ra.";

#[derive(Clone, Debug)]
pub struct CatalogSong {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub artists: Vec<CatalogArtist>,
    pub album: String,
    pub album_id: Option<String>,
    pub album_artist: String,
    pub artwork: Option<Artwork>,
    pub duration_ms: u32,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub release_date: Option<String>,
    pub genres: Vec<String>,
    pub isrc: Option<String>,
    pub audio_traits: Vec<String>,
    pub in_library: bool,
}

#[derive(Clone, Debug)]
pub struct CatalogAlbum {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub artists: Vec<CatalogArtist>,
    pub artwork: Option<Artwork>,
    pub track_count: Option<u32>,
    pub release_date: Option<String>,
    pub genres: Vec<String>,
    pub editorial_note: Option<String>,
    pub is_single: bool,
}

#[derive(Clone, Debug)]
pub struct CatalogArtist {
    pub id: String,
    pub name: String,
    pub artwork: Option<Artwork>,
    pub genres: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct CatalogPlaylist {
    pub id: String,
    pub name: String,
    pub curator: Option<String>,
    pub description: Option<String>,
    pub artwork: Option<Artwork>,
    pub track_count: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct SearchResults {
    pub songs: Vec<CatalogSong>,
    pub albums: Vec<CatalogAlbum>,
    pub artists: Vec<CatalogArtist>,
    pub playlists: Vec<CatalogPlaylist>,
}

#[derive(Clone, Debug)]
pub struct Charts {
    pub songs: Vec<CatalogSong>,
    pub albums: Vec<CatalogAlbum>,
    pub playlists: Vec<CatalogPlaylist>,
}

#[derive(Clone, Debug)]
pub struct Shelf {
    pub title: String,
    pub albums: Vec<CatalogAlbum>,
    pub playlists: Vec<CatalogPlaylist>,
    pub stations: Vec<CatalogPlaylist>,
}

fn is_recently_played(title: &str) -> bool {
    matches!(
        title.trim().to_lowercase().as_str(),
        "recently played"
            | "played recently"
            | "zuletzt gehört"
            | "kürzlich gespielt"
            | "récemment écoutés"
            | "récemment écouté"
            | "reproduits récemment"
            | "ascoltati di recente"
            | "reproduzidos recentemente"
    )
}

pub(super) fn album_id(item: &Value) -> Option<String> {
    text(&item["relationships"]["albums"]["data"][0]["id"])
}

fn note(notes: &Value) -> Option<String> {
    text(&notes["standard"]).or_else(|| text(&notes["short"]))
}

fn parse_song(item: &Value) -> Option<CatalogSong> {
    if !matches!(
        item["type"].as_str(),
        None | Some("songs" | "library-songs")
    ) {
        return None;
    }
    let id = text(&item["id"])?;
    let attributes = &item["attributes"];
    let artist = text(&attributes["artistName"]).unwrap_or_default();
    let in_library = id.starts_with("i.") || attributes["playParams"]["isLibrary"] == true;
    Some(CatalogSong {
        title: text(&attributes["name"])?,
        album: text(&attributes["albumName"]).unwrap_or_default(),
        album_id: album_id(item),
        album_artist: text(&attributes["albumArtistName"]).unwrap_or_else(|| artist.clone()),
        artwork: artwork(&attributes["artwork"]),
        duration_ms: count(&attributes["durationInMillis"]).unwrap_or(0),
        track_number: count(&attributes["trackNumber"]),
        disc_number: count(&attributes["discNumber"]),
        release_date: text(&attributes["releaseDate"]),
        genres: genres(&attributes["genreNames"]),
        isrc: text(&attributes["isrc"]),
        audio_traits: texts(&attributes["audioTraits"]),
        in_library,
        artists: parse_all(&item["relationships"]["artists"]["data"], parse_artist),
        artist,
        id,
    })
}

fn parse_album(item: &Value) -> Option<CatalogAlbum> {
    let attributes = &item["attributes"];
    Some(CatalogAlbum {
        id: text(&item["id"])?,
        title: text(&attributes["name"])?,
        artist: text(&attributes["artistName"]).unwrap_or_default(),
        artists: parse_all(&item["relationships"]["artists"]["data"], parse_artist),
        artwork: artwork(&attributes["artwork"]),
        track_count: count(&attributes["trackCount"]),
        release_date: text(&attributes["releaseDate"]),
        genres: genres(&attributes["genreNames"]),
        editorial_note: note(&attributes["editorialNotes"]),
        is_single: attributes["isSingle"] == true,
    })
}

fn parse_artist(item: &Value) -> Option<CatalogArtist> {
    let attributes = &item["attributes"];
    Some(CatalogArtist {
        id: text(&item["id"])?,
        name: text(&attributes["name"])?,
        artwork: artwork(&attributes["artwork"]),
        genres: genres(&attributes["genreNames"]),
    })
}

fn parse_playlist(item: &Value) -> Option<CatalogPlaylist> {
    let attributes = &item["attributes"];
    Some(CatalogPlaylist {
        id: text(&item["id"])?,
        name: text(&attributes["name"])?,
        curator: text(&attributes["curatorName"]),
        description: text(&attributes["description"]["standard"])
            .or_else(|| note(&attributes["editorialNotes"])),
        artwork: artwork(&attributes["artwork"]),
        track_count: count(&attributes["trackCount"]),
    })
}

fn parse_all<T>(items: &Value, parse: impl Fn(&Value) -> Option<T>) -> Vec<T> {
    list(items).iter().filter_map(parse).collect()
}

fn parse_shelf(item: &Value) -> Option<Shelf> {
    let attributes = &item["attributes"];
    if attributes["isGroupRecommendation"] == true {
        return None;
    }
    let contents = list(&item["relationships"]["contents"]["data"]);
    let of_type = |kind: &'static str| contents.iter().filter(move |item| item["type"] == kind);
    let shelf = Shelf {
        title: text(&attributes["title"]["stringForDisplay"]).unwrap_or_default(),
        albums: of_type("albums").filter_map(parse_album).collect(),
        playlists: of_type("playlists").filter_map(parse_playlist).collect(),
        stations: of_type("stations").filter_map(parse_playlist).collect(),
    };
    let empty = shelf.albums.is_empty() && shelf.playlists.is_empty() && shelf.stations.is_empty();
    (!empty).then_some(shelf)
}

impl Session {
    pub fn search(&self, storefront: &str, term: &str, limit: usize) -> Result<SearchResults> {
        let path = format!("/v1/catalog/{}/search", segment(storefront)?);
        let limit = limit.clamp(1, MAX_SEARCH_LIMIT).to_string();
        let reply = self.get(
            &path,
            &[
                ("term", term),
                ("types", "songs,albums,artists,playlists"),
                ("include[songs]", "artists"),
                ("include[albums]", "artists"),
                ("limit", &limit),
            ],
        )?;
        let results = &reply["results"];
        Ok(SearchResults {
            songs: parse_all(&results["songs"]["data"], parse_song),
            albums: parse_all(&results["albums"]["data"], parse_album),
            artists: parse_all(&results["artists"]["data"], parse_artist),
            playlists: parse_all(&results["playlists"]["data"], parse_playlist),
        })
    }

    pub fn charts(&self, storefront: &str, limit: usize) -> Result<Charts> {
        let path = format!("/v1/catalog/{}/charts", segment(storefront)?);
        let limit = limit.to_string();
        let reply = self.get(
            &path,
            &[("types", "songs,albums,playlists"), ("limit", &limit)],
        )?;
        let results = &reply["results"];
        Ok(Charts {
            songs: parse_all(&results["songs"][0]["data"], parse_song),
            albums: parse_all(&results["albums"][0]["data"], parse_album),
            playlists: parse_all(&results["playlists"][0]["data"], parse_playlist),
        })
    }

    pub fn recommendations(&self, storefront: &str, limit: usize) -> Result<Vec<Shelf>> {
        let _ = storefront;
        let limit = limit.to_string();
        let reply = self.get("/v1/me/recommendations", &[("limit", &limit)])?;
        Ok(parse_all(&reply["data"], parse_shelf))
    }

    pub fn album_tracks(&self, storefront: &str, album_id: &str) -> Result<Vec<CatalogSong>> {
        let path = format!(
            "/v1/catalog/{}/albums/{}/tracks?include=artists",
            segment(storefront)?,
            segment(album_id)?
        );
        let mut songs = self.collect(&path, parse_song)?;
        for song in &mut songs {
            song.album_id.get_or_insert_with(|| album_id.to_string());
        }
        Ok(songs)
    }

    pub fn artist_albums(&self, storefront: &str, artist_id: &str) -> Result<Vec<CatalogAlbum>> {
        let path = format!(
            "/v1/catalog/{}/artists/{}/albums",
            segment(storefront)?,
            segment(artist_id)?
        );
        self.collect_up_to(&path, RELEASE_PAGES, parse_album)
    }

    fn artist_views(&self, storefront: &str, artist_id: &str) -> Result<Value> {
        let path = format!(
            "/v1/catalog/{}/artists/{}",
            segment(storefront)?,
            segment(artist_id)?
        );
        let reply = self.get(
            &path,
            &[("views", "appears-on-albums,top-songs,similar-artists")],
        )?;
        Ok(reply["data"][0].clone())
    }

    fn songs_by_isrc(&self, storefront: &str, isrcs: &[String], include: &str) -> Result<Value> {
        let codes: Vec<&str> = isrcs
            .iter()
            .map(String::as_str)
            .filter(|code| code.chars().all(|c| c.is_ascii_alphanumeric()))
            .take(ISRC_LIMIT)
            .collect();
        if codes.is_empty() {
            return Ok(Value::Null);
        }
        let path = format!("/v1/catalog/{}/songs", segment(storefront)?);
        self.get(
            &path,
            &[("filter[isrc]", &codes.join(",")), ("include", include)],
        )
    }

    pub fn playlist_tracks(&self, storefront: &str, playlist_id: &str) -> Result<Vec<CatalogSong>> {
        let path = format!(
            "/v1/catalog/{}/playlists/{}/tracks?include=artists",
            segment(storefront)?,
            segment(playlist_id)?
        );
        self.collect(&path, parse_song)
    }

    pub fn station_tracks(&self, station_id: &str) -> Result<Vec<CatalogSong>> {
        let path = format!("/v1/me/stations/next-tracks/{}", segment(station_id)?);
        let query = [("limit", "10"), ("include[songs]", "artists")];
        let mut songs: Vec<CatalogSong> = Vec::new();
        for _ in 0..STATION_BATCHES {
            let reply = self.post(&path, &query, None)?;
            for song in parse_all(&reply["data"], parse_song) {
                if !songs.iter().any(|known| known.id == song.id) {
                    songs.push(song);
                }
            }
        }
        Ok(songs)
    }
}

pub struct AppleCatalog {
    session: Session,
    storefront: OnceLock<String>,
}

impl AppleCatalog {
    pub fn new(session: Session) -> Self {
        Self {
            session,
            storefront: OnceLock::new(),
        }
    }

    fn storefront(&self) -> Result<&str> {
        if let Some(storefront) = self.storefront.get() {
            return Ok(storefront);
        }
        let storefront = self.session.storefront()?;
        Ok(self.storefront.get_or_init(|| storefront))
    }
}

impl Catalog for AppleCatalog {
    fn search(&self, term: &str) -> Result<Vec<Item>> {
        let found = self
            .session
            .search(self.storefront()?, term, SEARCH_LIMIT)?;
        Ok(found
            .artists
            .into_iter()
            .map(artist_item)
            .chain(found.albums.into_iter().map(album_item))
            .chain(found.songs.into_iter().map(song_item))
            .chain(found.playlists.into_iter().map(playlist_item))
            .collect())
    }

    fn shelves(&self) -> Result<Vec<SourceShelf>> {
        let storefront = self.storefront()?;
        let recommended = self
            .session
            .recommendations(storefront, RECOMMENDATION_LIMIT);
        let charts = self.session.charts(storefront, CHART_LIMIT);
        let (recommended, charts) = match (recommended, charts) {
            (Err(e), Err(_)) => return Err(e),
            (recommended, charts) => (
                recommended.inspect_err(|e| warn!("could not load recommendations: {e:#}")),
                charts.inspect_err(|e| warn!("could not load charts: {e:#}")),
            ),
        };

        let mut shelves: Vec<SourceShelf> = recommended
            .unwrap_or_default()
            .into_iter()
            .map(|shelf| SourceShelf {
                recently_played: is_recently_played(&shelf.title),
                title: if shelf.title.is_empty() {
                    "Made for You".to_string()
                } else {
                    shelf.title
                },
                items: shelf
                    .albums
                    .into_iter()
                    .map(album_item)
                    .chain(shelf.playlists.into_iter().map(playlist_item))
                    .chain(shelf.stations.into_iter().map(playlist_item))
                    .collect(),
            })
            .collect();
        if let Ok(charts) = charts {
            let charted = [
                (
                    "Top Songs",
                    charts.songs.into_iter().map(song_item).collect(),
                ),
                (
                    "Top Albums",
                    charts.albums.into_iter().map(album_item).collect(),
                ),
                (
                    "Top Playlists",
                    charts.playlists.into_iter().map(playlist_item).collect(),
                ),
            ];
            shelves.extend(
                charted
                    .into_iter()
                    .map(|(title, items): (_, Vec<Item>)| SourceShelf {
                        title: title.to_string(),
                        items,
                        recently_played: false,
                    }),
            );
        }
        shelves.retain(|shelf| !shelf.items.is_empty());
        Ok(shelves)
    }

    fn tracks(&self, kind: ItemKind, id: &str) -> Result<Vec<Item>> {
        let storefront = self.storefront()?;
        let songs = match kind {
            ItemKind::Album => self.session.album_tracks(storefront, id)?,
            ItemKind::Playlist if id.starts_with(STATION_PREFIX) => {
                self.session.station_tracks(id)?
            }
            ItemKind::Playlist => self.session.playlist_tracks(storefront, id)?,
            ItemKind::Song | ItemKind::Artist => bail!("only albums and playlists have tracks"),
        };
        Ok(songs.into_iter().map(song_item).collect())
    }

    fn artist(&self, artist_id: &str) -> Result<ArtistPage> {
        let storefront = self.storefront()?;
        let mut releases = self.session.artist_albums(storefront, artist_id)?;
        releases.sort_by(|a, b| b.release_date.cmp(&a.release_date));
        let mut seen = HashSet::new();
        releases.retain(|album| seen.insert(title_letters(&album.title)));

        let artist = self.session.artist_views(storefront, artist_id)?;
        let view = |name: &str| &artist["views"][name]["data"];
        Ok(ArtistPage {
            artwork: artwork_url(artwork(&artist["attributes"]["artwork"])),
            releases: releases.into_iter().map(album_item).collect(),
            top_songs: parse_all(view("top-songs"), parse_song)
                .into_iter()
                .map(song_item)
                .collect(),
            appears_on: parse_all(view("appears-on-albums"), parse_album)
                .into_iter()
                .map(album_item)
                .collect(),
            similar: parse_all(view("similar-artists"), parse_artist)
                .into_iter()
                .map(artist_item)
                .collect(),
        })
    }

    fn find_artist(&self, name: &str, isrcs: &[String], titles: &[String]) -> Result<Option<Item>> {
        let storefront = self.storefront()?;
        let wanted = title_letters(name);
        let coded = self.session.songs_by_isrc(storefront, isrcs, "artists")?;
        let by_code = list(&coded["data"])
            .iter()
            .flat_map(|song| list(&song["relationships"]["artists"]["data"]))
            .filter_map(parse_artist)
            .find(|artist| title_letters(&artist.name) == wanted);
        if let Some(artist) = by_code {
            return Ok(Some(artist_item(artist)));
        }

        let owned: HashSet<String> = titles
            .iter()
            .map(|title| title_letters(&release_name(title)))
            .collect();
        let namesakes = self
            .session
            .search(storefront, name, SEARCH_LIMIT)?
            .artists
            .into_iter()
            .filter(|artist| title_letters(&artist.name) == wanted)
            .take(NAMESAKE_LIMIT);
        for artist in namesakes {
            let shares = owned.is_empty()
                || match self.session.artist_albums(storefront, &artist.id) {
                    Err(e) if matches!(e.downcast_ref(), Some(AppleError::Unavailable(_))) => {
                        continue;
                    }
                    albums => albums?,
                }
                .iter()
                .any(|album| owned.contains(&title_letters(&release_name(&album.title))));
            if shares {
                return Ok(Some(artist_item(artist)));
            }
        }
        Ok(None)
    }

    fn find_album(&self, title: &str, artist: &str, isrcs: &[String]) -> Result<Option<Item>> {
        let storefront = self.storefront()?;
        let wanted = title_letters(&release_name(title));
        let same_release =
            |album: &CatalogAlbum| title_letters(&release_name(&album.title)) == wanted;

        let coded = self.session.songs_by_isrc(storefront, isrcs, "albums")?;
        let mut hits: HashMap<String, (usize, CatalogAlbum)> = HashMap::new();
        for album in list(&coded["data"])
            .iter()
            .flat_map(|song| list(&song["relationships"]["albums"]["data"]))
            .filter_map(parse_album)
            .filter(same_release)
        {
            hits.entry(album.id.clone()).or_insert((0, album)).0 += 1;
        }
        let best = hits
            .into_values()
            .max_by(|a, b| (a.0, a.1.track_count, &b.1.id).cmp(&(b.0, b.1.track_count, &a.1.id)))
            .map(|(_, album)| album);
        if let Some(album) = best {
            return Ok(Some(album_item(album)));
        }

        let credited = title_letters(artist);
        if credited.is_empty() {
            return Ok(None);
        }
        let found = self
            .session
            .search(storefront, &format!("{artist} {title}"), SEARCH_LIMIT)?
            .albums
            .into_iter()
            .filter(same_release)
            .find(|album| {
                let theirs = title_letters(&album.artist);
                theirs.contains(&credited) || credited.contains(&theirs)
            });
        Ok(found.map(album_item))
    }

    fn songs_by_isrc(&self, isrcs: &[String]) -> Result<Vec<Item>> {
        let reply = self
            .session
            .songs_by_isrc(self.storefront()?, isrcs, "artists")?;
        Ok(parse_all(&reply["data"], parse_song)
            .into_iter()
            .map(song_item)
            .collect())
    }

    fn save_song(&self, id: &str) -> Result<RemoteSong> {
        let storefront = self.storefront()?;
        self.session.add_to_library(&[id.to_string()])?;
        self.session.library_song(storefront, id)
    }

    fn lyrics(&self, id: &str) -> Result<Option<CatalogLyrics>> {
        let id = if id.parse::<u64>().is_ok() {
            id.to_string()
        } else {
            let Some(catalog_id) = self.session.library_catalog_id(id)? else {
                return Ok(None);
            };
            catalog_id
        };
        let ttml = self.session.lyrics(self.storefront()?, &id)?;
        Ok(ttml.and_then(|ttml| crate::ttml::lyrics(&ttml)))
    }

    fn rate_song(&self, id: &str, rating: Option<i8>) -> Result<()> {
        self.session.rate(id, rating)
    }
}

fn artwork_url(artwork: Option<Artwork>) -> Option<String> {
    artwork.map(|artwork| artwork.url(ARTWORK_SIZE))
}

fn song_item(song: CatalogSong) -> Item {
    Item {
        artist: song.artist,
        artists: song.artists.into_iter().map(artist_item).collect(),
        artwork: artwork_url(song.artwork),
        album: Some(song.album).filter(|album| !album.is_empty()),
        album_id: song.album_id,
        duration_ms: song.duration_ms,
        track_number: song.track_number,
        release_date: song.release_date,
        genres: song.genres,
        isrc: song.isrc,
        ..Item::new(ItemKind::Song, song.id, song.title)
    }
}

fn album_item(album: CatalogAlbum) -> Item {
    Item {
        artist: album.artist,
        artists: album.artists.into_iter().map(artist_item).collect(),
        artwork: artwork_url(album.artwork),
        track_count: album.track_count,
        release_date: album.release_date,
        genres: album.genres,
        ..Item::new(ItemKind::Album, album.id, album.title)
    }
}

fn artist_item(artist: CatalogArtist) -> Item {
    Item {
        artwork: artwork_url(artist.artwork),
        genres: artist.genres,
        ..Item::new(ItemKind::Artist, artist.id, artist.name)
    }
}

fn playlist_item(playlist: CatalogPlaylist) -> Item {
    Item {
        artist: playlist.curator.unwrap_or_default(),
        artwork: artwork_url(playlist.artwork),
        track_count: playlist.track_count,
        ..Item::new(ItemKind::Playlist, playlist.id, playlist.name)
    }
}
