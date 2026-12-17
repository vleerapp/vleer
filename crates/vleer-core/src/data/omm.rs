use anyhow::{Result, anyhow};
use parking_lot::Mutex;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};
use ureq::Agent;
use ureq::http::Response;

use crate::data::db::{
    AlbumLookup, AlbumMetadata, ArtistMetadata, Database, SongBackfill, SongLookup,
};
use crate::data::images::priority::{self, Progress, Tier};
use crate::data::images::{
    prepare_image, resolve_album_image, resolve_song_file_image, write_with_retry,
};
use crate::data::jobs::{Bulk, Job, JobContext, Stop};
use crate::data::metadata::{normalize_isrc, normalize_upc};
use crate::data::models::Cuid;

const REFETCH_STATUS_KEY: &str = "metadata.refetch";
const BASE_URL: &str = "https://api.vleer.app/metadata/v1";
const WARM_BATCH: i64 = 64;
const MAX_NAME_CHARS: usize = 256;
const MAX_LOOKUP_VALUES: usize = 100;
const MAX_ISRC_VALUES: usize = 20;
const MAX_LOOKUP_CHARS: usize = 10_000;
const ARTWORK_SIZE: &str = "512";
const REQUEST_INTERVAL: Duration = Duration::from_millis(50);
const RATE_LIMIT_RETRIES: u32 = 5;
const MAX_RETRY_AFTER_SECS: u64 = 60;
const MAX_CONSECUTIVE_FAILURES: usize = 5;
const MAX_BACKOFF_ROUNDS: usize = 8;
const BULK_CONCURRENCY: usize = 3;
const BACKOFF_STEP: Duration = Duration::from_secs(15);
const MAX_BACKOFF: Duration = Duration::from_secs(120);
const FAILED_HOLD: Duration = Duration::from_secs(30);
const MAX_ITEM_ATTEMPTS: u32 = 3;
const DONE_HOLD: Duration = Duration::from_secs(3600);

type PreparedImage = (String, Option<Vec<u8>>);

#[derive(Clone, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Resource {
    Song(SongResource),
    Album(AlbumResource),
    Artist(ArtistResource),
}

impl Resource {
    fn id(&self) -> &str {
        match self {
            Self::Song(song) => &song.id,
            Self::Album(album) => &album.id,
            Self::Artist(artist) => &artist.id,
        }
    }

    fn artwork_url(&self) -> Option<&str> {
        match self {
            Self::Song(song) => song.attributes.artwork_url.as_deref(),
            Self::Album(album) => album.attributes.artwork_url.as_deref(),
            Self::Artist(artist) => artist.attributes.artwork_url.as_deref(),
        }
    }

    fn into_song(self) -> Option<SongResource> {
        match self {
            Self::Song(song) => Some(song),
            _ => None,
        }
    }

    fn into_album(self) -> Option<AlbumResource> {
        match self {
            Self::Album(album) => Some(album),
            _ => None,
        }
    }

    fn into_artist(self) -> Option<ArtistResource> {
        match self {
            Self::Artist(artist) => Some(artist),
            _ => None,
        }
    }
}

#[derive(Clone, Deserialize)]
pub(crate) struct SongResource {
    id: String,
    attributes: SongAttributes,
    #[serde(default)]
    relationships: Option<SongRelationships>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SongAttributes {
    name: String,
    album_name: Option<String>,
    artwork_url: Option<String>,
    isrc: Option<String>,
    track_number: Option<i32>,
    #[serde(default)]
    genres: Vec<String>,
    release_date: Option<String>,
    duration_ms: Option<i64>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct SongRelationships {
    #[serde(default)]
    albums: Option<List<AlbumResource>>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct List<T> {
    #[serde(default = "Vec::new")]
    data: Vec<T>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct AlbumResource {
    id: String,
    attributes: AlbumAttributes,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AlbumAttributes {
    name: String,
    artwork_url: Option<String>,
    upc: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
}

#[derive(Clone, Deserialize)]
struct ArtistResource {
    id: String,
    attributes: ArtistAttributes,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArtistAttributes {
    name: String,
    artwork_url: Option<String>,
}

#[derive(Deserialize)]
struct Single {
    data: Resource,
}

#[derive(Deserialize)]
struct Many {
    data: Vec<Resource>,
}

fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .http_status_as_error(false)
            .user_agent(concat!("vleer/", env!("CARGO_PKG_VERSION")))
            .build()
            .into()
    })
}

fn pass_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn throttle() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock();
    if let Some(previous) = *last {
        let elapsed = previous.elapsed();
        if elapsed < REQUEST_INTERVAL {
            std::thread::sleep(REQUEST_INTERVAL - elapsed);
        }
    }
    *last = Some(Instant::now());
}

fn blocking<F, T>(f: F) -> futures::channel::oneshot::Receiver<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    let (tx, rx) = futures::channel::oneshot::channel();
    let spawned = std::thread::Builder::new()
        .name("vleer-metadata-io".into())
        .spawn(move || {
            let _ = tx.send(f());
        });
    if let Err(e) = spawned {
        warn!("failed to spawn metadata IO thread: {e}");
    }
    rx
}

fn retry_after<B>(response: &Response<B>) -> Duration {
    let secs = ["retry-after", "x-ratelimit-after"]
        .iter()
        .find_map(|name| {
            response
                .headers()
                .get(*name)?
                .to_str()
                .ok()?
                .trim()
                .parse::<u64>()
                .ok()
        })
        .unwrap_or(1)
        .clamp(1, MAX_RETRY_AFTER_SECS);
    Duration::from_secs(secs)
}

fn sleep_unless_cancelled(duration: Duration, cancel: &AtomicBool) -> Result<()> {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if cancel.load(Ordering::Acquire) {
            return Err(anyhow!("metadata pass cancelled"));
        }
        std::thread::sleep(Duration::from_millis(100).min(deadline - Instant::now()));
    }
    Ok(())
}

fn get_json<T: serde::de::DeserializeOwned>(
    path: &str,
    query: &[(&str, &str)],
    cancel: &AtomicBool,
) -> Result<Option<T>> {
    let url = format!("{BASE_URL}{path}");

    for _ in 0..=RATE_LIMIT_RETRIES {
        if cancel.load(Ordering::Acquire) {
            return Err(anyhow!("metadata pass cancelled"));
        }
        throttle();
        let mut request = agent().get(&url);
        for (key, value) in query {
            request = request.query(*key, *value);
        }
        let mut response = match request.call() {
            Ok(response) => response,
            Err(e) => {
                warn!("metadata request failed: GET {url} {query:?} -> {e}");
                return Err(e.into());
            }
        };

        match response.status().as_u16() {
            200 => return Ok(Some(response.body_mut().read_json::<T>()?)),
            400 | 404 => return Ok(None),
            429 => {
                let wait = retry_after(&response);
                debug!("metadata API rate limited, waiting {wait:?}");
                sleep_unless_cancelled(wait, cancel)?;
            }
            status => {
                let body = response.body_mut().read_to_string().unwrap_or_default();
                if matches!(status, 503 | 504) && body.contains("Match failed") {
                    debug!("metadata request: GET {url} {query:?} -> no match");
                    return Ok(None);
                }
                warn!("metadata request: GET {url} {query:?} -> HTTP {status}, body: {body}");
                return Err(anyhow!("{path} returned HTTP {status}"));
            }
        }
    }

    Err(anyhow!("{path} stayed rate limited"))
}

fn clip(value: &str) -> &str {
    match value.char_indices().nth(MAX_NAME_CHARS) {
        Some((end, _)) => &value[..end],
        None => value,
    }
}

fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

const DECORATIONS: [&str; 16] = [
    "deluxe",
    "edition",
    "remaster",
    "remastered",
    "soundtrack",
    "motion",
    "picture",
    "feat",
    "ft",
    "featuring",
    "single",
    "ep",
    "bonus",
    "expanded",
    "anniversary",
    "from",
];

fn is_decoration(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .any(|token| DECORATIONS.contains(&token.to_lowercase().as_str()))
}

fn strip_decorations(title: &str) -> &str {
    let mut rest = title.trim();
    loop {
        let cut = match rest.chars().last() {
            Some(close @ (')' | ']')) => {
                let open = if close == ')' { '(' } else { '[' };
                rest.rfind(open)
                    .filter(|&i| i > 0 && is_decoration(&rest[i + 1..rest.len() - 1]))
            }
            _ => [" - ", " \u{2013} ", " \u{2014} "]
                .iter()
                .filter_map(|dash| rest.rfind(dash).map(|i| (i, dash.len())))
                .max_by_key(|(i, _)| *i)
                .filter(|(i, len)| is_decoration(&rest[i + len..]))
                .map(|(i, _)| i),
        };
        match cut {
            Some(i) => rest = rest[..i].trim_end(),
            None => return rest,
        }
    }
}

fn same_title(a: &str, b: &str) -> bool {
    let (na, nb) = (normalize(a), normalize(b));
    if na.is_empty() || nb.is_empty() {
        return false;
    }
    if na == nb {
        return true;
    }
    let (ca, cb) = (
        normalize(strip_decorations(a)),
        normalize(strip_decorations(b)),
    );
    !ca.is_empty() && ca == cb
}

fn credits(value: &str) -> Vec<String> {
    std::iter::once(value)
        .chain(value.split([',', ';', '&', '/']))
        .map(normalize)
        .filter(|name| !name.is_empty())
        .collect()
}

fn same_artist(a: &str, b: &str) -> bool {
    let theirs = credits(b);
    credits(a).iter().any(|name| theirs.contains(name))
}

fn valid_id(id: &str) -> bool {
    (1..=18).contains(&id.len()) && !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit())
}

fn bare_id(id: &str) -> &str {
    id.rsplit(':').next().unwrap_or(id)
}

fn known_id(id: &Option<String>, kind: &str) -> Option<String> {
    id.as_deref()
        .filter(|id| valid_id(id))
        .map(|id| format!("omm:{kind}:{id}"))
}

#[derive(Clone, Copy, Default)]
struct Scope<'a> {
    artist_id: Option<&'a str>,
    album_id: Option<&'a str>,
}

impl<'a> Scope<'a> {
    fn push(&self, query: &mut Vec<(&'static str, &'a str)>) {
        if let Some(id) = self.artist_id {
            query.push(("artist_id", id));
        }
        if let Some(id) = self.album_id {
            query.push(("album_id", id));
        }
    }
}

fn lookup_chunks(values: &[String], max_values: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut count = 0usize;
    for value in values {
        if value.is_empty() || value.contains(',') {
            continue;
        }
        let extra = if current.is_empty() {
            value.len()
        } else {
            value.len() + 1
        };
        if count >= max_values || current.len() + extra > MAX_LOOKUP_CHARS {
            chunks.push(std::mem::take(&mut current));
            count = 0;
        }
        if !current.is_empty() {
            current.push(',');
        }
        current.push_str(value);
        count += 1;
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

fn catalog(param: &str, values: &[String], cancel: &AtomicBool) -> Result<Vec<Resource>> {
    let mut found = Vec::new();
    let max_values = if param == "isrc" {
        MAX_ISRC_VALUES
    } else {
        MAX_LOOKUP_VALUES
    };
    for joined in lookup_chunks(values, max_values) {
        if let Some(many) = get_json::<Many>("/catalog", &[(param, joined.as_str())], cancel)? {
            found.extend(many.data);
        }
    }
    Ok(found)
}

fn identify(kind: &str, query: &[(&str, &str)], cancel: &AtomicBool) -> Result<Option<Resource>> {
    Ok(get_json::<Single>(&format!("/identify/{kind}"), query, cancel)?.map(|r| r.data))
}

fn identify_song(
    song: &SongLookup,
    scope: Scope,
    cancel: &AtomicBool,
) -> Result<Option<SongResource>> {
    let duration = song.duration.to_string();
    let mut query = vec![("name", clip(song.title.trim()))];
    if !song.artist.trim().is_empty() {
        query.push(("artist", clip(song.artist.trim())));
    }
    if let Some(album) = song
        .album
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
    {
        query.push(("album", clip(album)));
    }
    if song.duration > 0 {
        query.push(("duration", &duration));
    }
    scope.push(&mut query);
    Ok(identify("song", &query, cancel)?.and_then(Resource::into_song))
}

fn identify_song_scoped(song: &SongLookup, cancel: &AtomicBool) -> Result<Option<SongResource>> {
    let album = known_id(&song.album_omm, "album");
    let artist = known_id(&song.artist_omm, "artist");
    let scopes = [
        album.as_deref().map(|id| Scope {
            album_id: Some(id),
            artist_id: None,
        }),
        artist.as_deref().map(|id| Scope {
            artist_id: Some(id),
            album_id: None,
        }),
    ];
    for scope in scopes.into_iter().flatten() {
        let found =
            identify_song(song, scope, cancel)?.filter(|matched| accepts_song(matched, song));
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(
        identify_song(song, Scope::default(), cancel)?
            .filter(|matched| accepts_song(matched, song)),
    )
}

fn identify_album(
    album: &AlbumLookup,
    scope: Scope,
    cancel: &AtomicBool,
) -> Result<Option<AlbumResource>> {
    let mut query = vec![("name", clip(album.title.trim()))];
    if !album.artist.trim().is_empty() {
        query.push(("artist", clip(album.artist.trim())));
    }
    scope.push(&mut query);
    Ok(identify("album", &query, cancel)?.and_then(Resource::into_album))
}

fn identify_album_scoped(
    album: &AlbumLookup,
    cancel: &AtomicBool,
) -> Result<Option<AlbumResource>> {
    if let Some(id) = known_id(&album.artist_omm, "artist") {
        let scope = Scope {
            artist_id: Some(&id),
            album_id: None,
        };
        let found = identify_album(album, scope, cancel)?
            .filter(|matched| same_title(&matched.attributes.name, &album.title));
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(identify_album(album, Scope::default(), cancel)?
        .filter(|matched| same_title(&matched.attributes.name, &album.title)))
}

fn identify_artist(name: &str, cancel: &AtomicBool) -> Result<Option<ArtistResource>> {
    Ok(identify("artist", &[("name", clip(name))], cancel)?.and_then(Resource::into_artist))
}

fn songs_by_isrc(
    isrcs: &[String],
    cancel: &AtomicBool,
) -> Result<HashMap<String, Vec<SongResource>>> {
    let mut found: HashMap<String, Vec<SongResource>> = HashMap::new();
    for resource in catalog("isrc", isrcs, cancel)? {
        if let Some(song) = resource.into_song()
            && let Some(isrc) = song.attributes.isrc.as_deref().and_then(normalize_isrc)
        {
            found.entry(isrc).or_default().push(song);
        }
    }
    Ok(found)
}

fn upc_key(upc: &str) -> &str {
    upc.trim_start_matches('0')
}

fn albums_by_upc(
    upcs: &[String],
    cancel: &AtomicBool,
) -> Result<HashMap<String, Vec<AlbumResource>>> {
    let mut seen = HashSet::new();
    let mut values = Vec::new();
    for upc in upcs {
        let variants = [
            Some(upc.clone()),
            upc.strip_prefix('0')
                .filter(|_| upc.len() == 13)
                .map(str::to_string),
            (upc.len() == 12).then(|| format!("0{upc}")),
        ];
        for variant in variants.into_iter().flatten() {
            if seen.insert(variant.clone()) {
                values.push(variant);
            }
        }
    }

    let mut found: HashMap<String, Vec<AlbumResource>> = HashMap::new();
    for resource in catalog("upc", &values, cancel)? {
        if let Some(album) = resource.into_album()
            && let Some(upc) = album.attributes.upc.as_deref().and_then(normalize_upc)
        {
            found
                .entry(upc_key(&upc).to_string())
                .or_default()
                .push(album);
        }
    }
    Ok(found)
}

const MAX_DURATION_GAP_MS: i64 = 10_000;

fn accepts_song(candidate: &SongResource, song: &SongLookup) -> bool {
    if !same_title(&candidate.attributes.name, &song.title) {
        return false;
    }
    match candidate.attributes.duration_ms {
        Some(ms) if song.duration > 0 => (ms - song.duration as i64).abs() <= MAX_DURATION_GAP_MS,
        _ => true,
    }
}

fn song_albums(candidate: &SongResource) -> &[AlbumResource] {
    candidate
        .relationships
        .as_ref()
        .and_then(|r| r.albums.as_ref())
        .map_or(&[], |l| l.data.as_slice())
}

fn pick_song(candidates: Vec<SongResource>, song: &SongLookup) -> Option<SongResource> {
    let album = song.album.as_deref().map(str::to_lowercase);
    let known = known_id(&song.album_omm, "album");
    let in_known = |candidate: &SongResource| {
        known
            .as_deref()
            .is_some_and(|id| song_albums(candidate).iter().any(|a| a.id == id))
    };
    let accepted: Vec<SongResource> = candidates
        .into_iter()
        .filter(|candidate| accepts_song(candidate, song))
        .collect();
    if known.is_some() && !accepted.iter().any(in_known) {
        return None;
    }
    accepted.into_iter().min_by_key(|candidate| {
        let album_match = album.as_deref().is_some_and(|local| {
            candidate
                .attributes
                .album_name
                .as_deref()
                .is_some_and(|remote| remote.to_lowercase() == local)
                || song_albums(candidate)
                    .iter()
                    .any(|a| a.attributes.name.to_lowercase() == local)
        });
        let duration_gap = candidate
            .attributes
            .duration_ms
            .map(|ms| (ms - song.duration as i64).abs())
            .unwrap_or(i64::MAX);
        (!in_known(candidate), !album_match, duration_gap)
    })
}

fn pick_album(candidates: Vec<AlbumResource>, album: &AlbumLookup) -> Option<AlbumResource> {
    let title = album.title.trim().to_lowercase();
    candidates
        .into_iter()
        .filter(|candidate| same_title(&candidate.attributes.name, &album.title))
        .min_by_key(|candidate| candidate.attributes.name.to_lowercase() != title)
}

fn related_album<'a>(
    song: &'a SongResource,
    local_album: Option<&str>,
    known_album: Option<&str>,
) -> Option<&'a AlbumResource> {
    let albums = &song.relationships.as_ref()?.albums.as_ref()?.data;
    let local = local_album.map(str::trim).filter(|a| !a.is_empty());
    known_album
        .and_then(|id| albums.iter().find(|album| album.id == id))
        .or_else(|| {
            local.and_then(|local| {
                albums
                    .iter()
                    .find(|album| album.attributes.name.eq_ignore_ascii_case(local))
                    .or_else(|| {
                        albums
                            .iter()
                            .find(|album| same_title(&album.attributes.name, local))
                    })
            })
        })
        .or_else(|| (local.is_none() && albums.len() == 1).then(|| &albums[0]))
}

fn sized_artwork_url(artwork_url: &str) -> String {
    let url = artwork_url
        .replace("{w}", ARTWORK_SIZE)
        .replace("{h}", ARTWORK_SIZE);
    let Some((head, file)) = url.rsplit_once('/') else {
        return url;
    };
    let Some((dims, rest)) = file.split_once("bb.") else {
        return url;
    };
    match dims.split_once('x') {
        Some((w, h))
            if !w.is_empty()
                && !h.is_empty()
                && w.bytes().all(|b| b.is_ascii_digit())
                && h.bytes().all(|b| b.is_ascii_digit()) =>
        {
            format!("{head}/{ARTWORK_SIZE}x{ARTWORK_SIZE}bb.{rest}")
        }
        _ => url,
    }
}

fn download_artwork(artwork_url: &str) -> Result<Option<Vec<u8>>> {
    let url = sized_artwork_url(artwork_url);
    let mut response = match agent().get(&url).call() {
        Ok(response) => response,
        Err(e) => {
            warn!("artwork request failed: GET {url} -> {e}");
            return Err(e.into());
        }
    };

    match response.status().as_u16() {
        200 => match response.body_mut().read_to_vec() {
            Ok(bytes) => Ok(Some(bytes).filter(|b| !b.is_empty())),
            Err(e) => {
                warn!("artwork body read failed: GET {url} -> {e}");
                Err(e.into())
            }
        },
        404 | 410 => Ok(None),
        status => {
            let body = response.body_mut().read_to_string().unwrap_or_default();
            warn!("artwork request: GET {url} -> HTTP {status}, body: {body}");
            Err(anyhow!("artwork download returned HTTP {status}"))
        }
    }
}

async fn fetch_prepared_image(db: &Database, url: String) -> Result<Option<PreparedImage>> {
    let raw = blocking(move || download_artwork(&url))
        .await
        .map_err(|_| anyhow!("artwork download cancelled"))??;
    let Some(raw) = raw else {
        return Ok(None);
    };
    match prepare_image(db, raw).await {
        Ok(image) => Ok(Some(image)),
        Err(e) => {
            warn!("artwork could not be stored: {e}");
            Ok(None)
        }
    }
}

fn stored_image(image: &Option<PreparedImage>) -> Option<(&str, Option<&[u8]>)> {
    image
        .as_ref()
        .map(|(image_id, data)| (image_id.as_str(), data.as_deref()))
}

pub async fn fetch_artwork_urls(ids: Vec<String>) -> HashMap<String, String> {
    if ids.is_empty() {
        return HashMap::new();
    }
    let cancel = AtomicBool::new(false);
    match blocking(move || catalog("ids", &ids, &cancel)).await {
        Ok(Ok(found)) => found
            .iter()
            .filter_map(|resource| {
                let url = resource.artwork_url().filter(|url| !url.is_empty())?;
                Some((resource.id().to_string(), sized_artwork_url(url)))
            })
            .collect(),
        Ok(Err(e)) => {
            warn!("catalog artwork lookup failed: {e}");
            HashMap::new()
        }
        Err(_) => HashMap::new(),
    }
}

#[derive(Default)]
struct Skip {
    held: HashMap<Cuid, (Instant, bool)>,
    attempts: HashMap<Cuid, u32>,
    claimed: HashSet<Cuid>,
}

impl Skip {
    fn contains(&self, id: &Cuid) -> bool {
        self.claimed.contains(id)
            || self
                .held
                .get(id)
                .is_some_and(|(until, _)| *until > Instant::now())
    }

    fn claim(&mut self, id: &Cuid) -> bool {
        if self.contains(id) {
            return false;
        }
        self.claimed.insert(id.clone());
        true
    }

    fn release(&mut self, id: &Cuid) {
        self.claimed.remove(id);
    }

    fn hold(&mut self, id: Cuid, duration: Duration) {
        self.held.insert(id, (Instant::now() + duration, false));
    }

    fn fail(&mut self, id: Cuid) {
        let attempts = self.attempts.entry(id.clone()).or_default();
        *attempts += 1;
        if *attempts >= MAX_ITEM_ATTEMPTS {
            self.hold(id, DONE_HOLD);
        } else {
            self.held.insert(id, (Instant::now() + FAILED_HOLD, true));
        }
    }

    fn active(&self) -> usize {
        let now = Instant::now();
        self.held.values().filter(|(until, _)| *until > now).count()
    }

    fn retry_in(&self) -> Option<Duration> {
        let now = Instant::now();
        self.held
            .values()
            .filter(|(until, failed)| *failed && *until > now)
            .map(|(until, _)| *until - now)
            .min()
    }

    fn clear(&mut self) {
        self.held.clear();
        self.attempts.clear();
    }
}

#[derive(Default)]
pub struct MetadataCounts {
    pub songs: usize,
    pub artists: usize,
    pub albums: usize,
    pub bulk: usize,
}

#[derive(Clone)]
pub(crate) struct Pass {
    ctx: JobContext,
    db: Database,
    cancel: Arc<AtomicBool>,
    skip: Arc<Mutex<Skip>>,
    failures: Arc<AtomicUsize>,
    rounds: Arc<AtomicUsize>,
    counts: Arc<Mutex<MetadataCounts>>,
    progress: Arc<Mutex<Progress>>,
    library: Arc<Mutex<Progress>>,
    total: Arc<AtomicUsize>,
    done: Arc<AtomicUsize>,
    resolved: Arc<AtomicUsize>,
    unmatched: Arc<AtomicUsize>,
    failed: Arc<AtomicUsize>,
    logged_percent: Arc<AtomicUsize>,
    started: Instant,
    reset: bool,
}

impl Pass {
    pub fn new(ctx: &JobContext, reset: bool) -> Self {
        Self {
            ctx: ctx.clone(),
            db: ctx.db.clone(),
            cancel: ctx.cancel.clone(),
            skip: Arc::new(Mutex::new(Skip::default())),
            failures: Arc::new(AtomicUsize::new(0)),
            rounds: Arc::new(AtomicUsize::new(0)),
            counts: Arc::new(Mutex::new(MetadataCounts::default())),
            progress: Arc::new(Mutex::new(ctx.progress())),
            library: Arc::new(Mutex::new(ctx.library_progress())),
            total: Arc::new(AtomicUsize::new(0)),
            done: Arc::new(AtomicUsize::new(0)),
            resolved: Arc::new(AtomicUsize::new(0)),
            unmatched: Arc::new(AtomicUsize::new(0)),
            failed: Arc::new(AtomicUsize::new(0)),
            logged_percent: Arc::new(AtomicUsize::new(0)),
            started: Instant::now(),
            reset,
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    fn publish_progress(&self) {
        let total = self.total.load(Ordering::Acquire);
        if total == 0 {
            return;
        }
        let done = self.done.load(Ordering::Acquire).min(total);
        let ratio = done as f32 / total as f32;
        crate::status::status().set(
            REFETCH_STATUS_KEY,
            format!(
                "Refetching metadata: {done}/{total} - {:.0}%",
                ratio * 100.0
            ),
            Some(ratio),
            crate::status::StatusColor::Accent,
        );

        let percent = (ratio * 100.0) as usize;
        if self.logged_percent.fetch_max(percent, Ordering::AcqRel) < percent {
            info!(
                "metadata refetch {done}/{total} ({percent}%): resolved={} unmatched={} failed={} offline={} elapsed={:.0?}",
                self.resolved.load(Ordering::Acquire),
                self.unmatched.load(Ordering::Acquire),
                self.failed.load(Ordering::Acquire),
                self.offline(),
                self.started.elapsed(),
            );
        }
    }

    fn offline(&self) -> bool {
        self.failures.load(Ordering::Acquire) >= MAX_CONSECUTIVE_FAILURES
    }

    async fn reconnect(&self) -> bool {
        if self.cancelled() {
            return false;
        }
        if !self.offline() {
            return true;
        }

        let round = self.rounds.fetch_add(1, Ordering::AcqRel) + 1;
        if round > MAX_BACKOFF_ROUNDS {
            warn!("metadata lookups kept failing, giving up until the next scan");
            return false;
        }

        let wait = (BACKOFF_STEP * round as u32).min(MAX_BACKOFF);
        warn!("metadata lookups failing, retrying in {wait:?} (round {round})");
        if !self.sleep_or_wake(wait).await || self.cancelled() {
            return false;
        }

        self.skip.lock().clear();
        self.failures.store(0, Ordering::Release);
        true
    }

    async fn sleep_or_wake(&self, wait: Duration) -> bool {
        let seen = priority::WAKE.seen();
        let cancel = self.cancel.clone();
        let sleep = blocking(move || sleep_unless_cancelled(wait, &cancel));
        match futures::future::select(Box::pin(priority::WAKE.changed(seen)), sleep).await {
            futures::future::Either::Left(_) => false,
            futures::future::Either::Right((slept, _)) => slept.is_ok_and(|result| result.is_ok()),
        }
    }
}

impl Job for Pass {
    type Work = Work;

    fn name(&self) -> &'static str {
        "metadata"
    }

    fn bulk_concurrency(&self) -> usize {
        BULK_CONCURRENCY
    }

    fn exclusive(&self) -> Option<&'static tokio::sync::Mutex<()>> {
        Some(pass_lock())
    }

    fn prepare(&self) {
        let stale_format = self.db.has_stale_omm_ids().unwrap_or_else(|e| {
            warn!("could not check omm id format: {e}");
            false
        });
        if self.reset || stale_format {
            match self.db.reset_omm_ids(false) {
                Ok(()) => debug!("omm ids reset, refetching all metadata"),
                Err(e) => warn!("could not reset omm ids: {e}"),
            }
        }
        if self.reset {
            let total = self.db.count_pending_omm().unwrap_or(0);
            info!("metadata refetch started: {total} item(s) pending");
            self.total.store(total, Ordering::Release);
            self.done.store(0, Ordering::Release);
            self.publish_progress();
        }
    }

    fn priority(&self) -> Option<(Tier, Work)> {
        priority_work(&self.db, &self.skip.lock())
    }

    async fn bulk(&self) -> Bulk<Work> {
        next_bulk(self).await
    }

    async fn run(&self, tier: Tier, work: Work, _stop: &Stop) {
        if self.cancelled() || (tier == Tier::Bulk && self.offline()) {
            return;
        }
        let _ = run_work(self, tier, work).await;
    }

    async fn recover(&self) -> bool {
        self.reconnect().await
    }

    fn retry_in(&self) -> Option<Duration> {
        self.skip.lock().retry_in()
    }

    fn report(&self) {
        crate::status::status().clear(REFETCH_STATUS_KEY);
        self.progress.lock().flush();
        self.library.lock().flush();
        let report = {
            let mut counts = self.counts.lock();
            (counts.bulk > 0).then(|| std::mem::take(&mut *counts))
        };
        if let Some(counts) = report {
            info!(
                "Resolved metadata for {} artist(s), {} song(s) and {} album(s)",
                counts.artists, counts.songs, counts.albums
            );
            self.db.rebuild_search_index();
            crate::data::jobs::spawn_genre_covers(&self.ctx);
            self.ctx.library_changed();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Resolved,
    ResolvedWithImage,
    Unresolved,
    Skipped,
}

pub(crate) enum Work {
    Song(SongLookup, Vec<SongResource>),
    Artist(Cuid, String),
    Album(AlbumLookup, Vec<AlbumResource>),
}

impl Work {
    fn id(&self) -> Cuid {
        match self {
            Work::Song(song, _) => song.id.clone(),
            Work::Artist(id, _) => id.clone(),
            Work::Album(album, _) => album.id.clone(),
        }
    }
}

fn priority_work(db: &Database, skip: &Skip) -> Option<(Tier, Work)> {
    let snapshot = priority::snapshot();
    let playing: Vec<Cuid> = snapshot.playing.into_iter().collect();

    let song = |ids: &[Cuid]| {
        db.get_pending_songs_in(ids)
            .unwrap_or_default()
            .into_iter()
            .find(|song| !skip.contains(&song.id))
    };
    let artist = |ids: &[Cuid]| {
        db.get_pending_song_artists(ids)
            .unwrap_or_default()
            .into_iter()
            .find(|(id, _)| !skip.contains(id))
    };

    let song_album = |ids: &[Cuid]| {
        db.get_pending_song_albums(ids)
            .unwrap_or_default()
            .into_iter()
            .find(|album| !skip.contains(&album.id))
    };

    if let Some((id, name)) = artist(&playing) {
        return Some((Tier::Playing, Work::Artist(id, name)));
    }
    if let Some(found) = song_album(&playing) {
        return Some((Tier::Playing, Work::Album(found, Vec::new())));
    }
    if let Some(found) = song(&playing) {
        return Some((Tier::Playing, Work::Song(found, Vec::new())));
    }
    for (tier, ids) in [
        (Tier::Visible, &snapshot.songs),
        (Tier::Near, &snapshot.near_songs),
    ] {
        if let Some((id, name)) = artist(ids) {
            return Some((tier, Work::Artist(id, name)));
        }
        if let Some(found) = song_album(ids) {
            return Some((tier, Work::Album(found, Vec::new())));
        }
        if let Some(found) = song(ids) {
            return Some((tier, Work::Song(found, Vec::new())));
        }
    }
    for (tier, ids) in [
        (Tier::Visible, &snapshot.albums),
        (Tier::Near, &snapshot.near_albums),
    ] {
        let found = db
            .get_pending_albums_in(ids)
            .unwrap_or_default()
            .into_iter()
            .find(|album| !skip.contains(&album.id));
        if let Some(found) = found {
            return Some((tier, Work::Album(found, Vec::new())));
        }
    }
    None
}

async fn resolve_artist_metadata(pass: &Pass, artist_id: Cuid, name: String) -> Result<Outcome> {
    let db = pass.db.clone();
    let cancel = pass.cancel.clone();
    let trimmed = name.trim().to_string();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_NAME_CHARS {
        write_with_retry(move || db.mark_artist_unmatched(&artist_id)).await?;
        return Ok(Outcome::Unresolved);
    }

    let identified = blocking(move || {
        identify_artist(&trimmed, &cancel)
            .map(|found| found.filter(|artist| same_artist(&artist.attributes.name, &trimmed)))
    })
    .await
    .map_err(|_| anyhow!("artist lookup cancelled"))??;

    let Some(artist) = identified else {
        write_with_retry(move || db.mark_artist_unmatched(&artist_id)).await?;
        return Ok(Outcome::Unresolved);
    };

    let image = match artist
        .attributes
        .artwork_url
        .clone()
        .filter(|url| !url.is_empty())
    {
        Some(url) => fetch_prepared_image(&db, url).await?,
        None => None,
    };

    let has_artwork = image.is_some();
    let ArtistResource { id, attributes } = artist;
    let omm_id = bare_id(&id).to_string();
    let stored = write_with_retry(move || {
        db.store_artist_metadata(
            &artist_id,
            &ArtistMetadata {
                omm_id: &omm_id,
                name: &attributes.name,
                image: stored_image(&image),
            },
        )
    })
    .await?;

    Ok(outcome_of(stored.is_some(), has_artwork))
}

fn outcome_of(stored: bool, image: bool) -> Outcome {
    match (stored, image) {
        (true, true) => Outcome::ResolvedWithImage,
        (true, false) => Outcome::Resolved,
        (false, _) => Outcome::Unresolved,
    }
}

async fn resolve_song_metadata(
    pass: &Pass,
    song: SongLookup,
    candidates: Vec<SongResource>,
) -> Result<Outcome> {
    let db = pass.db.clone();
    let cancel = pass.cancel.clone();
    let song_id = song.id.clone();
    let title_for_log = song.title.clone();
    let title = song.title.trim();
    if title.is_empty() || title.chars().count() > MAX_NAME_CHARS {
        write_with_retry(move || db.mark_song_unmatched(&song_id)).await?;
        return Ok(Outcome::Unresolved);
    }

    let has_image = resolve_song_file_image(db.clone(), song_id.clone())
        .await
        .is_ok();

    let local_album = song.album.clone();
    let scoped_album = known_id(&song.album_omm, "album");
    let identified = blocking(move || {
        if let Some(matched) = pick_song(candidates, &song) {
            return Ok(Some(matched));
        }
        identify_song_scoped(&song, &cancel)
    })
    .await
    .map_err(|_| anyhow!("song lookup cancelled"))??;

    let Some(matched) = identified else {
        write_with_retry(move || db.mark_song_unmatched(&song_id)).await?;
        return Ok(Outcome::Unresolved);
    };

    let song_image = match matched
        .attributes
        .artwork_url
        .clone()
        .filter(|url| !url.is_empty())
    {
        Some(url) if !has_image => fetch_prepared_image(&db, url).await.unwrap_or_else(|e| {
            warn!("artwork for song {song_id} ({title_for_log}) skipped: {e}");
            None
        }),
        _ => None,
    };

    let related = related_album(&matched, local_album.as_deref(), scoped_album.as_deref());
    let local_name = local_album
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty());
    let off_album = related.is_none()
        && local_name.is_some_and(|local| {
            !matched
                .attributes
                .album_name
                .as_deref()
                .is_some_and(|name| same_title(name, local))
        });
    let upc = related
        .and_then(|album| album.attributes.upc.as_deref())
        .and_then(normalize_upc);
    let album_omm_id = related.map(|album| bare_id(&album.id).to_string());
    let album_artwork = related
        .and_then(|album| album.attributes.artwork_url.clone())
        .filter(|url| !url.is_empty());
    let album_image = match album_artwork {
        Some(url) if db.song_album_needs_image(&song_id)? => {
            fetch_prepared_image(&db, url).await.unwrap_or_else(|e| {
                warn!("album artwork for song {song_id} ({title_for_log}) skipped: {e}");
                None
            })
        }
        _ => None,
    };

    let album_genres = related
        .map(|album| album.attributes.genres.clone())
        .unwrap_or_default();
    let has_artwork = song_image.is_some() || album_image.is_some();
    let isrc = matched.attributes.isrc.as_deref().and_then(normalize_isrc);
    let omm_id = bare_id(&matched.id).to_string();
    let attributes = matched.attributes;
    let genres = if attributes.genres.is_empty() {
        album_genres
    } else {
        attributes.genres.clone()
    };
    let stored = write_with_retry(move || {
        let year = attributes
            .release_date
            .as_deref()
            .and_then(|d| d.get(..4))
            .filter(|y| y.bytes().all(|b| b.is_ascii_digit()));
        db.store_song_metadata(
            &song_id,
            &SongBackfill {
                omm_id: &omm_id,
                track_number: attributes.track_number.filter(|_| !off_album),
                year: year.filter(|_| !off_album),
                genres: &genres,
                image: stored_image(&song_image),
                isrc: isrc.as_deref(),
                upc: upc.as_deref(),
                album_image: stored_image(&album_image),
                album_omm_id: album_omm_id.as_deref(),
            },
        )
    })
    .await?;

    Ok(outcome_of(stored, has_artwork))
}

async fn resolve_album_metadata(
    pass: &Pass,
    album: AlbumLookup,
    candidates: Vec<AlbumResource>,
) -> Result<Outcome> {
    let db = pass.db.clone();
    let cancel = pass.cancel.clone();
    let album_id = album.id.clone();
    let title = album.title.trim();
    if title.is_empty() || title.chars().count() > MAX_NAME_CHARS {
        write_with_retry(move || db.mark_album_unmatched(&album_id)).await?;
        return Ok(Outcome::Unresolved);
    }

    let _ = resolve_album_image(db.clone(), album_id.clone()).await;

    let identified = blocking(move || {
        if let Some(matched) = pick_album(candidates, &album) {
            return Ok(Some(matched));
        }
        identify_album_scoped(&album, &cancel)
    })
    .await
    .map_err(|_| anyhow!("album lookup cancelled"))??;

    let Some(matched) = identified else {
        write_with_retry(move || db.mark_album_unmatched(&album_id)).await?;
        return Ok(Outcome::Unresolved);
    };

    let image = match matched
        .attributes
        .artwork_url
        .clone()
        .filter(|url| !url.is_empty())
    {
        Some(url) if db.album_needs_image(&album_id)? => {
            fetch_prepared_image(&db, url).await.unwrap_or_else(|e| {
                warn!("artwork for album {album_id} skipped: {e}");
                None
            })
        }
        _ => None,
    };

    let has_artwork = image.is_some();
    let upc = matched.attributes.upc.as_deref().and_then(normalize_upc);
    let omm_id = bare_id(&matched.id).to_string();
    let stored = write_with_retry(move || {
        db.store_album_metadata(
            &album_id,
            &AlbumMetadata {
                omm_id: &omm_id,
                upc: upc.as_deref(),
                image: stored_image(&image),
            },
        )
    })
    .await?;

    Ok(outcome_of(stored, has_artwork))
}

async fn run_work(pass: &Pass, tier: Tier, work: Work) -> Result<Outcome> {
    let id = work.id();
    if !pass.skip.lock().claim(&id) {
        return Ok(Outcome::Skipped);
    }
    let bump: fn(&mut MetadataCounts) = match &work {
        Work::Song(..) => |counts| counts.songs += 1,
        Work::Artist(..) => |counts| counts.artists += 1,
        Work::Album(..) => |counts| counts.albums += 1,
    };

    let outcome = match work {
        Work::Song(song, candidates) => resolve_song_metadata(pass, song, candidates).await,
        Work::Artist(artist_id, name) => resolve_artist_metadata(pass, artist_id, name).await,
        Work::Album(album, candidates) => resolve_album_metadata(pass, album, candidates).await,
    };

    let mut skip = pass.skip.lock();
    skip.release(&id);
    match &outcome {
        Ok(Outcome::Resolved | Outcome::ResolvedWithImage | Outcome::Unresolved) => {
            pass.failures.store(0, Ordering::Release);
            pass.rounds.store(0, Ordering::Release);
            if tier != Tier::Bulk {
                skip.hold(id.clone(), DONE_HOLD);
            }
            drop(skip);
            pass.done.fetch_add(1, Ordering::AcqRel);
            match outcome {
                Ok(Outcome::Unresolved) => pass.unmatched.fetch_add(1, Ordering::AcqRel),
                _ => pass.resolved.fetch_add(1, Ordering::AcqRel),
            };
            pass.publish_progress();
            if matches!(outcome, Ok(Outcome::Resolved | Outcome::ResolvedWithImage)) {
                debug!("metadata resolved for {id} tier={tier:?}");
                pass.library.lock().changed(tier);
                let mut counts = pass.counts.lock();
                bump(&mut counts);
                if tier == Tier::Bulk {
                    counts.bulk += 1;
                }
            }
            if matches!(outcome, Ok(Outcome::ResolvedWithImage)) {
                pass.progress.lock().changed(tier);
            }
        }
        Ok(Outcome::Skipped) => {}
        Err(e) => {
            warn!("metadata lookup for {id} failed: {e:#}");
            pass.failures.fetch_add(1, Ordering::AcqRel);
            pass.failed.fetch_add(1, Ordering::AcqRel);
            skip.fail(id);
        }
    }

    outcome
}

async fn song_works(pass: &Pass, batch: Vec<SongLookup>) -> Vec<Work> {
    let isrcs: Vec<String> = batch
        .iter()
        .filter_map(|song| song.isrc.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let by_isrc = if isrcs.is_empty() {
        HashMap::new()
    } else {
        let lookup_cancel = pass.cancel.clone();
        match blocking(move || songs_by_isrc(&isrcs, &lookup_cancel)).await {
            Ok(Ok(found)) => found,
            Ok(Err(e)) => {
                warn!("isrc batch lookup failed, falling back to identify: {e}");
                HashMap::new()
            }
            Err(_) => HashMap::new(),
        }
    };

    batch
        .into_iter()
        .map(|song| {
            let candidates = song
                .isrc
                .as_deref()
                .and_then(normalize_isrc)
                .and_then(|isrc| by_isrc.get(&isrc).cloned())
                .unwrap_or_default();
            Work::Song(song, candidates)
        })
        .collect()
}

async fn album_works(pass: &Pass, batch: Vec<AlbumLookup>) -> Vec<Work> {
    let upcs: Vec<String> = batch
        .iter()
        .filter_map(|album| album.upc.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let by_upc = if upcs.is_empty() {
        HashMap::new()
    } else {
        let lookup_cancel = pass.cancel.clone();
        match blocking(move || albums_by_upc(&upcs, &lookup_cancel)).await {
            Ok(Ok(found)) => found,
            Ok(Err(e)) => {
                warn!("upc batch lookup failed, falling back to identify: {e}");
                HashMap::new()
            }
            Err(_) => HashMap::new(),
        }
    };

    batch
        .into_iter()
        .map(|album| {
            let candidates = album
                .upc
                .as_deref()
                .and_then(|upc| by_upc.get(upc_key(upc)))
                .cloned()
                .unwrap_or_default();
            Work::Album(album, candidates)
        })
        .collect()
}

fn unskipped<T>(batch: Vec<T>, pass: &Pass, id: impl Fn(&T) -> &Cuid) -> Vec<T> {
    let skip = pass.skip.lock();
    batch
        .into_iter()
        .filter(|item| !skip.contains(id(item)))
        .collect()
}

async fn next_bulk(pass: &Pass) -> Bulk<Work> {
    if priority::file_busy() {
        return Bulk::WaitFile;
    }
    let limit = WARM_BATCH + pass.skip.lock().active() as i64;

    match pass.db.get_pending_artists(limit) {
        Ok(batch) => {
            let batch = unskipped(batch, pass, |(id, _)| id);
            if !batch.is_empty() {
                return Bulk::Works(
                    batch
                        .into_iter()
                        .map(|(id, name)| Work::Artist(id, name))
                        .collect(),
                );
            }
        }
        Err(e) => {
            warn!("metadata pass could not list artists: {e}");
            return Bulk::Done;
        }
    }

    match pass.db.get_pending_albums(limit) {
        Ok(batch) => {
            let batch = unskipped(batch, pass, |album| &album.id);
            if !batch.is_empty() {
                return Bulk::Works(album_works(pass, batch).await);
            }
        }
        Err(e) => {
            warn!("metadata pass could not list albums: {e}");
            return Bulk::Done;
        }
    }

    match pass.db.get_pending_songs(limit, false) {
        Ok(batch) => {
            let batch = unskipped(batch, pass, |song| &song.id);
            if !batch.is_empty() {
                return Bulk::Works(song_works(pass, batch).await);
            }
        }
        Err(e) => {
            warn!("metadata pass could not list songs: {e}");
            return Bulk::Done;
        }
    }

    Bulk::Done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_match_exactly_apart_from_edition_decoration() {
        let ost = "Dune: Part Three (Original Motion Picture Soundtrack)";
        assert!(!same_title(
            "Dune: Part Two (Original Motion Picture Soundtrack)",
            ost
        ));
        assert!(!same_title(
            "Desert Chant (from \"Dune: Part Three\") - Single",
            ost
        ));
        assert!(!same_title("Vol. 1", "Vol. 2"));
        assert!(!same_title("Song - Part 2", "Song"));
        assert!(same_title("Dune: Part Three", ost));
        assert!(same_title("Album", "Album (Deluxe Edition)"));
        assert!(same_title(
            "Desert Chant (from \"Dune: Part Three\") - Single",
            "Desert Chant"
        ));
    }

    #[test]
    fn artists_match_on_any_credit() {
        assert!(same_artist("Hans Zimmer", "Timothée Chalamet, Hans Zimmer"));
        assert!(!same_artist("Hans Zimmer", "Hans Zimmerman"));
    }

    #[test]
    fn single_release_is_not_taken_for_a_different_local_album() {
        let body = r#"{"data":[{"id":"omm:song:1","type":"song",
            "attributes":{"name":"Desert Chant","albumName":"Desert Chant - Single","artistNames":["Hans Zimmer"]},
            "relationships":{"albums":{"data":[{"id":"omm:album:9","type":"album",
                "attributes":{"name":"Desert Chant - Single","trackCount":1}}]}}}]}"#;
        let many: Many = serde_json::from_str(body).unwrap();
        let song = many.data[0].clone().into_song().unwrap();
        assert!(
            related_album(
                &song,
                Some("Dune: Part Three (Original Motion Picture Soundtrack)"),
                None
            )
            .is_none()
        );
        assert!(related_album(&song, None, None).is_some());
        assert!(related_album(&song, Some("Desert Chant - Single"), None).is_some());
    }

    #[test]
    fn parses_a_song_with_nested_albums() {
        let body = r#"{"data":[{"id":"omm:song:1234567890","type":"song",
            "attributes":{"name":"Song","albumName":"Album","artistNames":["Artist"],"isrc":"USRC17607839",
                "durationMs":180000,"genres":["Pop"],"releaseDate":"2020-01-02","trackNumber":3},
            "relationships":{"albums":{"data":[{"id":"omm:album:2345678901","type":"album",
                "attributes":{"name":"Album","trackCount":10,"artistNames":["Artist"],"upc":"602455878540",
                    "artworkUrl":"https://x/{w}x{h}bb.jpg"}}]},
                "artists":{"data":[{"id":"omm:artist:3456789012","type":"artist",
                    "attributes":{"name":"Artist","genres":["Pop"]}}]}}},
            {"id":"omm:artist:3456789012","type":"artist","attributes":{"name":"Artist"}}]}"#;
        let many: Many = serde_json::from_str(body).unwrap();
        assert_eq!(many.data.len(), 2);
        let song = many.data[0].clone().into_song().unwrap();
        assert_eq!(song.attributes.duration_ms, Some(180_000));
        let album = related_album(&song, Some("album"), None).unwrap();
        assert_eq!(album.attributes.upc.as_deref(), Some("602455878540"));
        assert!(many.data[1].clone().into_artist().is_some());
    }

    #[test]
    fn chunks_lookup_values_by_count_and_size() {
        let values: Vec<String> = (0..250).map(|i| format!("v{i}")).collect();
        let chunks = lookup_chunks(&values, MAX_LOOKUP_VALUES);
        assert_eq!(chunks.len(), 3);
        assert!(
            chunks
                .iter()
                .all(|c| c.split(',').count() <= MAX_LOOKUP_VALUES)
        );
        let wide: Vec<String> = (0..50).map(|_| "x".repeat(400)).collect();
        assert!(
            lookup_chunks(&wide, MAX_LOOKUP_VALUES)
                .iter()
                .all(|c| c.len() <= MAX_LOOKUP_CHARS)
        );
    }

    #[test]
    fn skip_claims_and_gives_up_after_repeated_failures() {
        let id = Cuid::for_genre("x");
        let mut skip = Skip::default();
        assert!(skip.claim(&id));
        assert!(!skip.claim(&id));
        skip.release(&id);
        assert!(skip.claim(&id));
        skip.release(&id);

        skip.fail(id.clone());
        assert!(skip.contains(&id));
        assert!(skip.retry_in().is_some());
        skip.fail(id.clone());
        skip.fail(id.clone());
        assert!(skip.retry_in().is_none());
        assert!(skip.contains(&id));
        skip.clear();
        assert!(!skip.contains(&id));
    }

    #[test]
    fn priority_work_prefers_playing_then_visible_and_respects_skip() {
        use crate::data::db::{BatchTrack, ScanCache};

        let path =
            std::path::PathBuf::from(format!("/tmp/vleer_omm_prio_{}.db", std::process::id()));
        let db = Database::new(&path).unwrap();
        let paths = ["/a.flac", "/b.flac", "/c.flac"];
        let tracks: Vec<BatchTrack> = paths
            .iter()
            .map(|file_path| BatchTrack {
                title: "T",
                artists: &[],
                genres: &[],
                album: None,
                album_artist: None,
                file_path,
                audio_hash: file_path,
                format: None,
                bitrate: None,
                duration: 1000,
                track_number: None,
                year: None,
                recheck_image: false,
                file_size: 1,
                file_modified: 1,
                lufs: None,
                isrc: None,
                upc: None,
                omm_song_id: None,
                omm_album_id: None,
                omm_artist_id: None,
                disc_number: None,
                mbid: None,
            })
            .collect();
        db.upsert_tracks(&tracks, &mut ScanCache::default())
            .unwrap();
        let id = |path: &str| db.get_song_by_path(path).unwrap().unwrap().id;
        let (a, b, c) = (id("/a.flac"), id("/b.flac"), id("/c.flac"));

        priority::set_playing(Some(c.clone()));
        priority::set_visible_songs(vec![b.clone(), a.clone()], Vec::new());

        let mut skip = Skip::default();
        let (tier, work) = priority_work(&db, &skip).unwrap();
        assert!(tier == Tier::Playing && work.id() == c);

        skip.hold(c.clone(), Duration::from_secs(60));
        let (tier, work) = priority_work(&db, &skip).unwrap();
        assert!(tier == Tier::Visible && work.id() == b);

        skip.hold(b, Duration::from_secs(60));
        skip.hold(a, Duration::from_secs(60));
        assert!(priority_work(&db, &skip).is_none());

        priority::set_playing(None);
        priority::clear_visible();
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(format!("{}-wal", path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", path.display()));
    }

    #[test]
    fn wake_signal_releases_waiters() {
        let signal = priority::Signal::new();
        let seen = signal.seen();
        signal.fire();
        futures::executor::block_on(signal.changed(seen));
    }

    #[test]
    fn validates_ids_and_names() {
        assert!(valid_id("1005712044"));
        assert!(!valid_id("omm:artist:1005712044"));
        assert!(!valid_id("0123"));
        assert!(!valid_id(""));
        assert_eq!(
            known_id(&Some("1005712044".into()), "artist").as_deref(),
            Some("omm:artist:1005712044")
        );
        assert!(known_id(&Some(String::new()), "album").is_none());
        assert_eq!(bare_id("omm:artist:1005712044"), "1005712044");
        assert!(same_title("Hello (Remastered)", "hello remastered"));
        assert!(!same_title("Hello", "Goodbye"));
    }

    #[test]
    fn clips_to_the_spec_length() {
        assert_eq!(clip(&"é".repeat(300)).chars().count(), MAX_NAME_CHARS);
        assert_eq!(clip("short"), "short");
    }
}
