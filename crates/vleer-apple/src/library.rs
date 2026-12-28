use super::catalog::album_id;
use super::{
    PAGE_SIZE, Page, Session, artwork, count, genres, list, segment, send, text, with_json,
};
use crate::AppleError;
use anyhow::{Context, Result};
use reqwest::Method;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;
use tracing::warn;
use vleer_db::models::{RemotePlaylist, RemoteSong};

const COVER_SIZE: u32 = 600;
const CATALOG_CHUNK: usize = 50;
const LOOKUP_ATTEMPTS: usize = 5;
const LOOKUP_DELAY: Duration = Duration::from_secs(1);

struct LibrarySong {
    song: RemoteSong,
    catalog_id: Option<String>,
}

fn number(value: &Value) -> Option<i32> {
    count(value)
        .filter(|n| *n > 0)
        .and_then(|n| i32::try_from(n).ok())
}

fn cover_id(attributes: &Value) -> Option<String> {
    artwork(&attributes["artwork"]).map(|art| art.url(COVER_SIZE))
}

fn release_title(album: String) -> String {
    [" - Single", " - EP"]
        .iter()
        .find_map(|suffix| album.strip_suffix(suffix))
        .filter(|title| !title.trim().is_empty())
        .map_or_else(|| album.clone(), str::to_string)
}

fn parse_library_song(item: &Value) -> Option<LibrarySong> {
    let attributes = &item["attributes"];
    let song = RemoteSong {
        id: text(&item["id"])?,
        title: text(&attributes["name"])?,
        album: text(&attributes["albumName"]).map(release_title),
        artists: text(&attributes["artistName"]).into_iter().collect(),
        genres: genres(&attributes["genreNames"]),
        track_number: number(&attributes["trackNumber"]),
        disc_number: number(&attributes["discNumber"]),
        year: attributes["releaseDate"]
            .as_str()
            .and_then(|date| date.get(..4))
            .and_then(|year| year.parse().ok()),
        duration: number(&attributes["durationInMillis"]).unwrap_or(0),
        cover_id: cover_id(attributes),
        ..Default::default()
    };
    Some(LibrarySong {
        song,
        catalog_id: text(&attributes["playParams"]["catalogId"]),
    })
}

fn apply_catalog(song: &mut RemoteSong, item: &Value) {
    let attributes = &item["attributes"];
    let lossless = list(&attributes["audioTraits"])
        .iter()
        .filter_map(Value::as_str)
        .any(|name| name.starts_with("lossless"));
    let artists: Vec<String> = list(&item["relationships"]["artists"]["data"])
        .iter()
        .filter_map(|artist| text(&artist["attributes"]["name"]))
        .collect();
    if !artists.is_empty() {
        song.artists = artists;
    }
    song.isrc = text(&attributes["isrc"]);
    let joined = (song.artists.len() > 1)
        .then(|| text(&attributes["artistName"]))
        .flatten();
    song.album_artist = text(&attributes["albumArtistName"])
        .filter(|album_artist| Some(album_artist) != joined.as_ref());
    song.album_id = album_id(item);
    song.format = Some(if lossless { "alac" } else { "aac" }.to_string());
}

fn parse_library_playlist(item: &Value) -> Option<RemotePlaylist> {
    let attributes = &item["attributes"];
    Some(RemotePlaylist {
        id: text(&item["id"])?,
        name: text(&attributes["name"])?,
        owner: None,
        readonly: attributes["canEdit"] != true,
        cover_id: cover_id(attributes),
        song_count: None,
    })
}

fn library_tracks(ids: &[String]) -> Value {
    ids.iter()
        .map(|id| json!({ "id": id, "type": "library-songs" }))
        .collect()
}

fn rating_path(id: &str) -> Result<String> {
    let kind = if id.starts_with("i.") {
        "library-songs"
    } else {
        "songs"
    };
    Ok(format!("/v1/me/ratings/{kind}/{}", segment(id)?))
}

impl Session {
    fn enrich(&self, songs: &mut [LibrarySong], storefront: &mut Option<Option<String>>) {
        let ids: Vec<&str> = songs
            .iter()
            .filter_map(|entry| entry.catalog_id.as_deref())
            .collect();
        if ids.is_empty() {
            return;
        }
        let storefront = storefront.get_or_insert_with(|| {
            self.storefront()
                .and_then(|id| segment(&id).map(str::to_string))
                .inspect_err(|e| warn!("could not read the apple music storefront: {e:#}"))
                .ok()
        });
        let Some(storefront) = storefront else {
            return;
        };
        let path = format!("/v1/catalog/{storefront}/songs");
        let mut found: HashMap<String, Value> = HashMap::new();
        for chunk in ids.chunks(CATALOG_CHUNK) {
            let query = [("ids", chunk.join(",")), ("include", "artists".to_string())];
            let query: Vec<(&str, &str)> = query
                .iter()
                .map(|(key, value)| (*key, value.as_str()))
                .collect();
            match self.get(&path, &query) {
                Ok(reply) => found.extend(
                    list(&reply["data"])
                        .iter()
                        .filter_map(|item| Some((text(&item["id"])?, item.clone()))),
                ),
                Err(e) => warn!("could not read apple music catalog details: {e:#}"),
            }
        }
        for entry in songs {
            if let Some(item) = entry.catalog_id.as_ref().and_then(|id| found.get(id)) {
                apply_catalog(&mut entry.song, item);
            }
        }
    }

    pub fn library_songs(&self, offset: usize, limit: usize) -> Result<Page<RemoteSong>> {
        let limit = limit.clamp(1, PAGE_SIZE).to_string();
        let offset = offset.to_string();
        let reply = self.get(
            "/v1/me/library/songs",
            &[("limit", &limit), ("offset", &offset)],
        )?;
        let mut songs: Vec<LibrarySong> = list(&reply["data"])
            .iter()
            .filter_map(parse_library_song)
            .collect();
        self.enrich(&mut songs, &mut None);
        Ok(Page {
            items: songs.into_iter().map(|entry| entry.song).collect(),
            total: count(&reply["meta"]["total"]).map(|n| n as usize),
        })
    }

    pub fn library_marker(&self) -> Result<String> {
        let songs = self.get("/v1/me/library/songs", &[("limit", "1")])?;
        let total = count(&songs["meta"]["total"]).context("apple music sent no song count")?;
        let recent = self.get("/v1/me/library/recently-added", &[("limit", "10")])?;
        let ids: Vec<&str> = list(&recent["data"])
            .iter()
            .filter_map(|item| item["id"].as_str())
            .collect();
        Ok(format!("library:{total}:{}", ids.join(",")))
    }

    pub fn all_library_songs(
        &self,
        report: &dyn Fn(Option<f32>, usize),
    ) -> Result<Vec<RemoteSong>> {
        let mut songs = Vec::new();
        let mut storefront = None;
        self.pages("/v1/me/library/songs", usize::MAX, |reply| {
            let mut page: Vec<LibrarySong> = list(&reply["data"])
                .iter()
                .filter_map(parse_library_song)
                .collect();
            self.enrich(&mut page, &mut storefront);
            songs.extend(page.into_iter().map(|entry| entry.song));
            let ratio = count(&reply["meta"]["total"])
                .map(|total| (songs.len() as f32 / total.max(1) as f32).min(1.0));
            report(ratio, songs.len());
        })?;
        Ok(songs)
    }

    pub fn library_playlists(&self) -> Result<Vec<RemotePlaylist>> {
        self.collect("/v1/me/library/playlists", parse_library_playlist)
    }

    pub fn library_playlist_tracks(&self, id: &str, _storefront: &str) -> Result<Vec<String>> {
        let path = format!("/v1/me/library/playlists/{}/tracks", segment(id)?);
        self.collect(&path, |item| text(&item["id"]))
    }

    pub fn add_to_library(&self, catalog_ids: &[String]) -> Result<()> {
        for id in catalog_ids {
            segment(id)?;
        }
        let ids = catalog_ids.join(",");
        self.post("/v1/me/library", &[("ids[songs]", &ids)], None)?;
        Ok(())
    }

    fn find_library_song(&self, lookup: &str) -> Result<Option<LibrarySong>> {
        let reply = self.get(lookup, &[])?;
        let Some(id) = text(&reply["data"][0]["id"]) else {
            return Ok(None);
        };
        let reply = self.get(&format!("/v1/me/library/songs/{}", segment(&id)?), &[])?;
        Ok(parse_library_song(&reply["data"][0]))
    }

    pub fn library_catalog_id(&self, library_id: &str) -> Result<Option<String>> {
        let reply = self.get("/v1/me/library/songs", &[("ids", segment(library_id)?)])?;
        let Some(item) = list(&reply["data"]).first() else {
            return Ok(None);
        };
        Ok(text(&item["attributes"]["playParams"]["catalogId"]))
    }

    pub fn uploaded_asset(&self, library_id: &str) -> Result<String> {
        let url = format!("{}/WebObjects/MZPlay.woa/wa/webPlayback", self.play_base);
        let body = json!({ "universalLibraryId": segment(library_id)?, "isLibrary": true });
        let request = with_json(self.request(Method::POST, url), &body);
        let reply: Value =
            serde_json::from_reader(send(request)?).context("apple music sent an invalid reply")?;
        text(&reply["songList"][0]["assets"][0]["URL"])
            .filter(|url| url.starts_with("https://"))
            .ok_or_else(|| {
                let reason = text(&reply["customerMessage"]).unwrap_or("no file".into());
                AppleError::Unavailable(reason).into()
            })
    }

    pub fn library_song(&self, storefront: &str, catalog_id: &str) -> Result<RemoteSong> {
        let lookup = format!(
            "/v1/catalog/{}/songs/{}/library",
            segment(storefront)?,
            segment(catalog_id)?
        );
        for attempt in 1..=LOOKUP_ATTEMPTS {
            match self.find_library_song(&lookup) {
                Ok(Some(mut entry)) => {
                    entry.catalog_id = Some(catalog_id.to_string());
                    let mut storefront = Some(Some(storefront.to_string()));
                    self.enrich(std::slice::from_mut(&mut entry), &mut storefront);
                    return Ok(entry.song);
                }
                Err(e) if !matches!(e.downcast_ref(), Some(AppleError::Unavailable(_))) => {
                    return Err(e);
                }
                _ if attempt < LOOKUP_ATTEMPTS => std::thread::sleep(LOOKUP_DELAY),
                _ => {}
            }
        }
        Err(AppleError::Unavailable("the song did not show up in the library".into()).into())
    }

    pub fn rate(&self, id: &str, rating: Option<i8>) -> Result<()> {
        let path = rating_path(id)?;
        match rating {
            Some(value) => self.put(
                &path,
                &json!({ "type": "rating", "attributes": { "value": value } }),
            ),
            None => self.delete(&path),
        }
    }

    pub fn love(&self, id: &str) -> Result<()> {
        self.rate(id, Some(1))
    }

    pub fn unlove(&self, id: &str) -> Result<()> {
        self.rate(id, None)
    }

    pub fn add_playlist_tracks(&self, id: &str, song_ids: &[String]) -> Result<()> {
        let path = format!("/v1/me/library/playlists/{}/tracks", segment(id)?);
        let body = json!({ "data": library_tracks(song_ids) });
        self.post(&path, &[], Some(&body))?;
        Ok(())
    }

    pub fn create_playlist(&self, name: &str, song_ids: &[String]) -> Result<String> {
        let body = json!({
            "attributes": { "name": name },
            "relationships": { "tracks": { "data": library_tracks(song_ids) } },
        });
        let reply = self.post("/v1/me/library/playlists", &[], Some(&body))?;
        text(&reply["data"][0]["id"]).context("apple music sent no playlist")
    }
}
