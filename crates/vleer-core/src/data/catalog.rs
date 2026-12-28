use crate::data::db::{Database, release_name, title_letters};
use crate::data::images::save_artist_artwork;
pub use crate::data::models::{ArtistPage, Catalog, Item, Shelf};
use crate::data::models::{CatalogKey, Cuid, ItemKind, Server, ServerKind, Song};
use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use tracing::warn;
use vleer_apple::{AppleCatalog, AppleError};

pub fn library_matches(db: &Database, items: &[Item]) -> Result<Vec<Option<Cuid>>> {
    let keys: Vec<CatalogKey> = items.iter().map(Item::key).collect();
    db.library_matches(&keys)
}

pub fn library_singles(db: &Database, items: &[Item]) -> Result<Vec<Option<Cuid>>> {
    let titles: Vec<Option<String>> = items
        .iter()
        .map(|item| {
            (item.kind == ItemKind::Album && item.track_count == Some(1))
                .then(|| release_name(&item.title))
        })
        .collect();
    let keys: Vec<CatalogKey> = items
        .iter()
        .zip(&titles)
        .filter_map(|(item, title)| {
            Some(CatalogKey {
                kind: ItemKind::Song,
                title: title.as_deref()?,
                artist: &item.artist,
                isrc: None,
            })
        })
        .collect();
    let mut found = db.library_matches(&keys)?.into_iter();
    Ok(titles
        .iter()
        .map(|title| title.as_ref().and_then(|_| found.next().flatten()))
        .collect())
}

const ISRC_BATCH: usize = 20;

pub fn remember_matches(db: &Database, found: &[(Cuid, String)]) {
    let found: Vec<(Cuid, Option<String>)> = found
        .iter()
        .map(|(song, catalog_id)| (song.clone(), Some(catalog_id.clone())))
        .collect();
    if let Err(e) = db.store_apple_matches(&found, true) {
        warn!("could not remember what is on apple music: {e:#}");
    }
}

pub fn match_step(db: &Database) -> Result<bool> {
    let Some(server) = source(db)? else {
        return Ok(false);
    };
    let pending = db.unmatched_apple_songs()?;
    let coded: Vec<(&Cuid, String)> = pending
        .iter()
        .filter(|song| !song.tried)
        .filter_map(|song| Some((&song.id, isrc_key(song.isrc.as_deref()?)?)))
        .take(ISRC_BATCH)
        .collect();
    if !coded.is_empty() {
        let isrcs: Vec<String> = coded.iter().map(|(_, isrc)| isrc.clone()).collect();
        let items = request(db, &server, |catalog| catalog.songs_by_isrc(&isrcs))?;
        let (found, missed): (Vec<_>, Vec<_>) = coded
            .into_iter()
            .map(|(song, isrc)| {
                let item = items
                    .iter()
                    .find(|item| item.isrc.as_deref().and_then(isrc_key) == Some(isrc.clone()));
                (song.clone(), item.map(|item| item.id.clone()))
            })
            .partition(|(_, catalog_id)| catalog_id.is_some());
        db.store_apple_matches(&found, true)?;
        db.store_apple_matches(&missed, false)?;
        return Ok(true);
    }
    let Some(first) = pending.first() else {
        return Ok(false);
    };
    if let Some(album_id) = &first.album_id {
        match album_page(db, album_id) {
            Ok(Some((_, tracks))) => {
                fill_album(db, album_id, &tracks)?;
            }
            Ok(None) => {}
            Err(e) if matches!(e.downcast_ref(), Some(AppleError::Unavailable(_))) => {}
            Err(e) => return Err(e),
        }
    }
    let done: Vec<(Cuid, Option<String>)> = pending
        .iter()
        .filter(|song| song.album_id == first.album_id)
        .map(|song| (song.id.clone(), None))
        .collect();
    db.store_apple_matches(&done, true)?;
    Ok(true)
}

fn isrc_key(code: &str) -> Option<String> {
    let key: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_uppercase();
    (!key.is_empty()).then_some(key)
}

pub fn same_release(a: &str, b: &str) -> bool {
    title_letters(&release_name(a)) == title_letters(&release_name(b))
}

pub const HELD_PREFIX: &str = "catalog:";

pub fn hold(db: &Database, item: &Item) -> Cuid {
    let id = Cuid::from(format!("{HELD_PREFIX}{}", item.id));
    let mut artists: Vec<String> = item
        .artists
        .iter()
        .map(|artist| artist.title.clone())
        .collect();
    if artists.is_empty() && !item.artist.is_empty() {
        artists.push(item.artist.clone());
    }
    let song = Song {
        id: id.clone(),
        title: item.title.clone(),
        artists,
        album_id: None,
        file_path: None,
        genres: item.genres.clone(),
        date: item.release_date.clone(),
        duration: i32::try_from(item.duration_ms).unwrap_or(i32::MAX),
        image_id: item.artwork.clone(),
        track_number: item.track_number.and_then(|n| i32::try_from(n).ok()),
        favorite: false,
        lufs: None,
        isrc: item.isrc.clone(),
        pinned: false,
        date_added: String::new(),
        date_updated: String::new(),
    };
    db.hold_song(song, item.clone());
    id
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Suggest {
    More,
    Less,
}

static SUGGESTED: LazyLock<Mutex<HashMap<Cuid, Suggest>>> = LazyLock::new(Mutex::default);

pub fn is_apple_song(db: &Database, song_id: &Cuid) -> bool {
    db.song_origin(song_id)
        .servers
        .iter()
        .any(|tag| tag.kind == ServerKind::Apple)
}

pub fn suggested(song_id: &Cuid) -> Option<Suggest> {
    SUGGESTED.lock().get(song_id).copied()
}

pub fn suggest(db: &Database, song_id: &Cuid, wanted: Option<Suggest>) -> Result<()> {
    let server = source(db)?.context("the source was removed")?;
    let apple_id = match song_id.as_str().strip_prefix(HELD_PREFIX) {
        Some(id) => id.to_string(),
        None => db
            .remote_choices(song_id)?
            .into_iter()
            .find(|choice| choice.server.id == server.id)
            .map(|choice| choice.remote_id)
            .or(db.apple_match(song_id)?)
            .context("this song is not on Apple Music")?,
    };
    let rating = wanted.map(|wanted| match wanted {
        Suggest::More => 1,
        Suggest::Less => -1,
    });
    request(db, &server, |catalog| catalog.rate_song(&apple_id, rating))?;
    let mut suggested = SUGGESTED.lock();
    match wanted {
        Some(wanted) => suggested.insert(song_id.clone(), wanted),
        None => suggested.remove(song_id),
    };
    Ok(())
}

pub fn playable(db: &Database, items: &[Item]) -> Result<Vec<Cuid>> {
    let matches = library_matches(db, items)?;
    Ok(items
        .iter()
        .zip(matches)
        .map(|(item, id)| id.unwrap_or_else(|| hold(db, item)))
        .collect())
}

pub fn source(db: &Database) -> Result<Option<Server>> {
    Ok(db
        .get_servers()?
        .into_iter()
        .find(|server| server.kind.has_catalog()))
}

static OPEN: LazyLock<Mutex<HashMap<Cuid, Arc<dyn Catalog>>>> = LazyLock::new(Mutex::default);

pub fn forget(server_id: &Cuid) {
    OPEN.lock().remove(server_id);
}

fn connect(db: &Database, server: &Server) -> Result<Arc<dyn Catalog>> {
    if let Some(catalog) = OPEN.lock().get(&server.id) {
        return Ok(catalog.clone());
    }
    let catalog: Arc<dyn Catalog> = match server.kind {
        ServerKind::Apple => Arc::new(AppleCatalog::new(vleer_apple::Session::new(
            &crate::data::sync::load_secret(db, &server.id)?,
        )?)),
        ServerKind::Subsonic => bail!("{} has no catalog", server.name),
    };
    OPEN.lock().insert(server.id.clone(), catalog.clone());
    Ok(catalog)
}

pub fn request<T>(
    db: &Database,
    server: &Server,
    send: impl FnOnce(&dyn Catalog) -> Result<T>,
) -> Result<T> {
    let result = send(connect(db, server)?.as_ref());
    if result.is_err() {
        forget(&server.id);
    }
    result
}

pub fn save_song(db: &Database, server: &Server, catalog_id: &str) -> Result<Cuid> {
    let song = request(db, server, |catalog| catalog.save_song(catalog_id))?;
    db.apply_server_listing(&server.id, std::slice::from_ref(&song), false, None, None)?;
    db.rebuild_search_index();
    let saved = db
        .server_song_map(&server.id)?
        .remote_to_local
        .remove(&song.id)
        .context("the song was not saved")?;
    let held = db.get_song(&Cuid::from(format!("{HELD_PREFIX}{catalog_id}")))?;
    if let Some(lufs) = held.and_then(|song| song.lufs) {
        db.store_songs_lufs(&[(saved.clone(), lufs)])?;
    }
    Ok(saved)
}

#[derive(Clone, Debug)]
pub enum Track {
    Owned { song: Box<Song>, on_apple: bool },
    Catalog(Box<Item>),
}

impl Track {
    pub fn duration_ms(&self) -> i64 {
        match self {
            Track::Owned { song, .. } => i64::from(song.duration),
            Track::Catalog(item) => i64::from(item.duration_ms),
        }
    }
}

fn codes<'a>(songs: impl IntoIterator<Item = &'a Song>) -> Vec<String> {
    songs
        .into_iter()
        .filter_map(|song| song.isrc.as_deref())
        .filter_map(isrc_key)
        .collect()
}

pub fn artist_named(db: &Database, name: &str) -> Result<Option<Item>> {
    let Some(server) = source(db)? else {
        return Ok(None);
    };
    request(db, &server, |catalog| catalog.find_artist(name, &[], &[]))
}

pub fn cover_urls(db: &Database, song_id: &Cuid) -> Result<(Option<String>, Option<String>)> {
    let Some(server) = source(db)? else {
        return Ok((None, None));
    };
    let item = match db.held_item(song_id) {
        Some(item) => Some(item),
        None => {
            let Some(song) = db.get_song(song_id)? else {
                return Ok((None, None));
            };
            let artist = song.artists.first().cloned().unwrap_or_default();
            let credited = title_letters(&artist);
            request(db, &server, |catalog| {
                catalog.search(format!("{artist} {}", song.title).trim())
            })?
            .into_iter()
            .find(|item| {
                item.kind == ItemKind::Song
                    && same_release(&item.title, &song.title)
                    && title_letters(&item.artist).contains(&credited)
            })
        }
    };
    let Some(item) = item else {
        return Ok((None, None));
    };
    let credit = item.artists.first();
    let artist = match credit.and_then(|artist| artist.artwork.clone()) {
        Some(url) => Some(url),
        None => {
            let name = credit.map_or(item.artist.as_str(), |artist| artist.title.as_str());
            let isrcs: Vec<String> = item.isrc.iter().cloned().collect();
            request(db, &server, |catalog| {
                catalog.find_artist(name, &isrcs, &[])
            })?
            .and_then(|artist| artist.artwork)
        }
    };
    Ok((item.artwork, artist))
}

pub fn missing_artist_artwork(db: &Database) -> Result<Vec<(Cuid, String)>> {
    let Some(server) = source(db)? else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for (artist_id, name) in db.apple_artists_without_image()? {
        let songs = db.get_songs_by_ids(&db.get_artist_song_ids(&artist_id)?)?;
        let titles: Vec<String> = songs.iter().map(|song| song.title.clone()).collect();
        let isrcs = codes(&songs);
        let artist = match request(db, &server, |catalog| {
            catalog.find_artist(&name, &isrcs, &titles)
        }) {
            Ok(artist) => artist,
            Err(e) => {
                warn!("could not find an artist picture: {e:#}");
                continue;
            }
        };
        if let Some(artwork) = artist.and_then(|artist| artist.artwork) {
            found.push((artist_id, artwork));
        }
    }
    Ok(found)
}

fn find_owned_artist(db: &Database, server: &Server, artist_id: &Cuid) -> Result<Option<Item>> {
    let Some(artist) = db.get_artist(artist_id)? else {
        return Ok(None);
    };
    let songs = db.get_songs_by_ids(&db.get_artist_song_ids(artist_id)?)?;
    let mut titles: Vec<String> = songs.iter().map(|song| song.title.clone()).collect();
    titles.extend(
        db.get_artist_albums(artist_id, false)?
            .into_iter()
            .map(|album| album.title),
    );
    let isrcs = codes(&songs);
    let found = request(db, server, |catalog| {
        catalog.find_artist(&artist.name, &isrcs, &titles)
    })?;
    if let Some(artwork) = found.as_ref().and_then(|found| found.artwork.as_deref())
        && let Err(e) = save_artist_artwork(db, artist_id, artwork)
    {
        warn!("could not save the artist picture: {e:#}");
    }
    Ok(found)
}

pub fn fill_artist_images(db: &Database, artist_ids: &[Cuid]) -> Result<bool> {
    let Some(server) = source(db)? else {
        return Ok(false);
    };
    let has_image = |id: &Cuid| -> Result<bool> {
        Ok(db
            .get_artist(id)?
            .is_some_and(|artist| artist.image_id.is_some()))
    };
    let mut filled = false;
    for artist_id in artist_ids {
        if has_image(artist_id)? {
            continue;
        }
        if let Err(e) = find_owned_artist(db, &server, artist_id) {
            warn!("could not find an artist picture: {e:#}");
            continue;
        }
        filled |= has_image(artist_id)?;
    }
    Ok(filled)
}

pub fn artist_page(db: &Database, artist_id: &Cuid) -> Result<Option<ArtistPage>> {
    let Some(server) = source(db)? else {
        return Ok(None);
    };
    let Some(found) = find_owned_artist(db, &server, artist_id)? else {
        return Ok(None);
    };
    request(db, &server, |catalog| catalog.artist(&found.id).map(Some))
}

pub fn missing_releases(db: &Database, artist_id: &Cuid, releases: &[Item]) -> Result<Vec<Item>> {
    let mut owned = db.get_artist_albums(artist_id, false)?;
    owned.extend(db.get_artist_albums(artist_id, true)?);
    let owned: HashSet<String> = owned
        .iter()
        .map(|album| title_letters(&release_name(&album.title)))
        .collect();
    Ok(releases
        .iter()
        .filter(|release| !owned.contains(&title_letters(&release_name(&release.title))))
        .cloned()
        .collect())
}

pub fn album_page(db: &Database, album_id: &Cuid) -> Result<Option<(Item, Vec<Item>)>> {
    let (Some(server), Some(album)) = (source(db)?, db.get_album(album_id)?) else {
        return Ok(None);
    };
    let songs = db.get_album_songs(album_id)?;
    let artist = album
        .artists
        .first()
        .or_else(|| songs.first().and_then(|song| song.artists.first()))
        .cloned()
        .unwrap_or_default();
    let isrcs = codes(&songs);
    request(db, &server, |catalog| {
        let Some(found) = catalog.find_album(&album.title, &artist, &isrcs)? else {
            return Ok(None);
        };
        let tracks = catalog.tracks(ItemKind::Album, &found.id)?;
        Ok(Some((found, tracks)))
    })
}

pub fn fill_album(db: &Database, album_id: &Cuid, tracks: &[Item]) -> Result<Vec<Track>> {
    let songs = db.get_album_songs(album_id)?;
    let matches = library_matches(db, tracks)?;
    let elsewhere: Vec<Cuid> = matches.iter().flatten().cloned().collect();
    let elsewhere: HashMap<Cuid, Song> = db
        .get_songs_by_ids(&elsewhere)?
        .into_iter()
        .map(|song| (song.id.clone(), song))
        .collect();
    let elsewhere = matches
        .iter()
        .map(|id| id.as_ref().and_then(|id| elsewhere.get(id).cloned()))
        .collect();
    let filled = arrange(songs, tracks, elsewhere);
    let found: Vec<(Cuid, String)> = filled
        .iter()
        .zip(tracks)
        .filter_map(|(track, item)| match track {
            Track::Owned {
                song,
                on_apple: true,
            } => Some((song.id.clone(), item.id.clone())),
            _ => None,
        })
        .collect();
    remember_matches(db, &found);
    Ok(filled)
}

fn arrange(songs: Vec<Song>, tracks: &[Item], elsewhere: Vec<Option<Song>>) -> Vec<Track> {
    let mut left: Vec<Option<Song>> = songs.into_iter().map(Some).collect();
    let mut take = |wanted: &dyn Fn(&Song) -> bool| {
        left.iter_mut()
            .find(|song| song.as_ref().is_some_and(wanted))
            .and_then(Option::take)
    };
    let mut filled: Vec<Track> = tracks
        .iter()
        .zip(elsewhere)
        .map(|(track, other)| {
            let code = |song: &Song| {
                track
                    .isrc
                    .as_ref()
                    .is_some_and(|isrc| song.isrc.as_ref() == Some(isrc))
            };
            let own = take(&code).or_else(|| {
                take(&|song| title_letters(&song.title) == title_letters(&track.title))
            });
            match own.or(other) {
                Some(song) => Track::Owned {
                    song: Box::new(song),
                    on_apple: true,
                },
                None => Track::Catalog(Box::new(track.clone())),
            }
        })
        .collect();
    filled.extend(left.into_iter().flatten().map(|song| Track::Owned {
        song: Box::new(song),
        on_apple: false,
    }));
    filled
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, isrc: Option<&str>) -> Song {
        Song {
            id: Cuid::new(),
            title: title.to_string(),
            artists: Vec::new(),
            album_id: None,
            file_path: None,
            genres: Vec::new(),
            date: None,
            duration: 0,
            image_id: None,
            track_number: None,
            favorite: false,
            lufs: None,
            isrc: isrc.map(str::to_string),
            pinned: false,
            date_added: String::new(),
            date_updated: String::new(),
        }
    }

    #[test]
    fn a_held_song_is_found_by_id_but_stays_out_of_the_library() {
        let dir = std::env::temp_dir().join(format!("vleer_held_{}", Cuid::new()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::new(&dir.join("library.db")).unwrap();
        let mut item = Item::new(ItemKind::Song, "42".to_string(), "Outside".to_string());
        item.artist = "Someone".to_string();
        item.duration_ms = 1500;

        let ids = playable(&db, std::slice::from_ref(&item)).unwrap();
        assert_eq!(ids, [Cuid::from(format!("{HELD_PREFIX}42"))]);

        let song = db.get_song(&ids[0]).unwrap().unwrap();
        assert_eq!(song.title, "Outside");
        assert_eq!(song.artists, ["Someone"]);
        assert_eq!(song.duration, 1500);
        assert_eq!(db.get_songs_by_ids(&ids).unwrap().len(), 1);
        assert_eq!(db.count_songs(None).unwrap(), 0);
        assert_eq!(db.held_item(&ids[0]), Some(item.clone()));

        db.store_songs_lufs(&[(ids[0].clone(), -7.5)]).unwrap();
        hold(&db, &item);
        assert_eq!(db.get_song(&ids[0]).unwrap().unwrap().lufs, Some(-7.5));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_album_is_filled_in_apple_order_and_keeps_its_extras() {
        let track =
            |id: &str, title: &str| Item::new(ItemKind::Song, id.to_string(), title.to_string());
        let songs = vec![song("Bonus", None), song("Second (Live)", None)];
        let tracks = [track("1", "First"), track("2", "Second [Live]")];

        let filled = arrange(songs, &tracks, vec![None, None]);

        let names: Vec<(bool, String)> = filled
            .into_iter()
            .map(|slot| match slot {
                Track::Owned { song, .. } => (true, song.title),
                Track::Catalog(item) => (false, item.title),
            })
            .collect();
        assert_eq!(
            names,
            [
                (false, "First".to_string()),
                (true, "Second (Live)".to_string()),
                (true, "Bonus".to_string()),
            ]
        );
    }
}
