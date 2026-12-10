use crate::data::models::RemoteSong;
use anyhow::{Result, anyhow, bail};
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};
use ureq::Agent;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

const API_VERSION: &str = "1.16.1";
const CLIENT_NAME: &str = "vleer";
const PAGE_SIZE: usize = 500;
const MAX_PAGES: usize = 10_000;
const MAX_RESPONSE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_COVER_BYTES: u64 = 16 * 1024 * 1024;
const MAX_STREAM_BYTES: u64 = 4 * 1024 * 1024 * 1024;

const PLACEHOLDERS: [&str; 2] = ["[Unknown Album]", "[Unknown Artist]"];
const ERROR_TOKEN_UNSUPPORTED: i64 = 41;
const ERROR_AUTH_UNSUPPORTED: i64 = 42;

#[derive(Debug)]
pub struct ApiError {
    pub code: i64,
    pub message: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "server error {}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

#[derive(Debug)]
pub struct Listing {
    pub songs: Vec<RemoteSong>,
    pub complete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Marker {
    Scanning,
    Unknown,
    At(String),
}

impl Marker {
    pub fn song_count(&self) -> Option<usize> {
        let Marker::At(at) = self else {
            return None;
        };
        at.strip_prefix("scan:")?
            .rsplit(':')
            .next()?
            .parse::<usize>()
            .ok()
            .filter(|count| *count > 0)
    }
}

pub type Progress<'a> = &'a dyn Fn(Option<f32>, usize);

#[derive(Debug, Default)]
pub struct JuuzDelta {
    pub token: i64,
    pub songs: Vec<RemoteSong>,
    pub deleted: Vec<String>,
}

pub struct StreamResponse {
    pub start: u64,
    pub total: u64,
    pub ranged: bool,
    pub content_type: String,
    pub reader: Box<dyn std::io::Read + Send>,
}

pub fn looks_like_error_body(len: u64, first: Option<u8>) -> bool {
    len < 2048 && matches!(first, Some(b'{') | Some(b'<'))
}

fn parse_content_range(value: &str) -> Option<(u64, u64)> {
    let rest = value.trim().strip_prefix("bytes")?.trim();
    let (span, total) = rest.split_once('/')?;
    let (start, _) = span.split_once('-')?;
    Some((start.trim().parse().ok()?, total.trim().parse().ok()?))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePlaylist {
    pub id: String,
    pub name: String,
    pub owner: Option<String>,
    pub readonly: bool,
    pub cover_id: Option<String>,
    pub song_count: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthKind {
    ApiKey,
    Token,
    Password,
}

impl AuthKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApiKey => "apikey",
            Self::Token => "token",
            Self::Password => "password",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "apikey" => Some(Self::ApiKey),
            "token" => Some(Self::Token),
            "password" => Some(Self::Password),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ServerInfo {
    pub open_subsonic: bool,
    pub extensions: HashMap<String, Vec<i64>>,
}

impl ServerInfo {
    pub fn supports(&self, extension: &str) -> bool {
        self.extensions.contains_key(extension)
    }

    pub fn derives_song_ids_from_audio(&self) -> bool {
        self.extensions.keys().any(|name| name.starts_with("juuz"))
    }
}

#[derive(Clone)]
pub struct Client {
    agent: Agent,
    stream_agent: Agent,
    base: String,
    auth: AuthKind,
    username: String,
    secret: String,
    pub info: ServerInfo,
}

pub fn is_unreachable(error: &anyhow::Error) -> bool {
    let message = error.to_string();
    message.contains("server not found") || message.contains("could not reach the server")
}

pub fn juuz_song_id(audio_hash: &str, album_id: &str) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut key = Vec::with_capacity(8 + audio_hash.len() + album_id.len());
    key.extend_from_slice(b"song\x1f");
    key.extend_from_slice(audio_hash.as_bytes());
    key.push(0x1f);
    key.extend_from_slice(album_id.as_bytes());
    let mut n = xxhash_rust::xxh3::xxh3_128(&key);
    let mut out = [b'0'; 24];
    for slot in out.iter_mut().rev() {
        *slot = DIGITS[(n % 36) as usize];
        n /= 36;
    }
    if out[0].is_ascii_digit() {
        out[0] = b'a' + (out[0] - b'0');
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn is_juuz_song_id(audio_hash: &str, album_id: &str, id: &str) -> bool {
    let mut key = Vec::with_capacity(8 + audio_hash.len() + album_id.len());
    key.extend_from_slice(b"song\x1f");
    key.extend_from_slice(audio_hash.as_bytes());
    key.push(0x1f);
    key.extend_from_slice(album_id.as_bytes());
    let last = (xxhash_rust::xxh3::xxh3_128(&key) % 36) as u8;
    let digit = if last < 10 {
        b'0' + last
    } else {
        b'a' + last - 10
    };
    id.len() == 24 && id.as_bytes()[23] == digit && juuz_song_id(audio_hash, album_id) == id
}

pub fn normalize_url(url: &str) -> Result<String> {
    let url = url.trim();
    if url.is_empty() {
        bail!("server address is empty");
    }
    let url = if url.contains("://") {
        url.to_string()
    } else {
        format!("https://{url}")
    };
    let parsed = url::Url::parse(&url).map_err(|_| anyhow!("server address is not a valid url"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        bail!("server address must be an http or https url");
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        bail!("put the username and password in their own fields");
    }
    let base = url.split(['?', '#']).next().unwrap_or_default();
    let base = base.trim_end_matches('/');
    Ok(base.strip_suffix("/rest").unwrap_or(base).to_string())
}

fn text(value: &Value, key: &str) -> Option<String> {
    match value.get(key)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
    .filter(|s| !s.trim().is_empty())
}

fn number(value: &Value, key: &str) -> Option<i64> {
    match value.get(key)? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn positive(value: &Value, key: &str) -> Option<i32> {
    number(value, key)
        .filter(|n| *n > 0)
        .and_then(|n| i32::try_from(n).ok())
}

fn clock(ms: i64) -> String {
    format!(
        "{:02}:{:02}.{:02}",
        ms / 60_000,
        (ms / 1000) % 60,
        (ms % 1000) / 10
    )
}

fn word_stamped(cue_line: &Value) -> Option<String> {
    let full = cue_line.get("value")?.as_str()?;
    let cues = list(cue_line, "cue");
    let offset = |cue: &Value| number(cue, "byteStart").and_then(|n| usize::try_from(n).ok());
    let mut out = String::new();
    for (i, cue) in cues.iter().enumerate() {
        let from = if i == 0 { 0 } else { offset(cue)? };
        let to = match cues.get(i + 1) {
            Some(next) => offset(next)?,
            None => full.len(),
        };
        out.push_str(&format!(
            "<{}>{}",
            clock(number(cue, "start")?),
            full.get(from..to)?
        ));
    }
    if let Some(end) = cues.last().and_then(|cue| number(cue, "end")) {
        out.push_str(&format!("<{}>", clock(end)));
    }
    (!out.is_empty()).then_some(out)
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn names(value: &Value, list_key: &str, single_key: &str) -> Vec<String> {
    let many: Vec<String> = list(value, list_key)
        .iter()
        .filter_map(|entry| text(entry, "name"))
        .collect();
    if many.is_empty() {
        text(value, single_key).into_iter().collect()
    } else {
        many
    }
}

fn known(value: &str) -> bool {
    !PLACEHOLDERS
        .iter()
        .any(|placeholder| value.eq_ignore_ascii_case(placeholder))
}

fn codec_of(song: &Value) -> Option<String> {
    let suffix = text(song, "suffix")?.to_ascii_lowercase();
    Some(match suffix.as_str() {
        "m4a" | "mp4" | "mp4a" => {
            if number(song, "bitRate").is_some_and(|kbps| kbps > 600) {
                "alac".to_string()
            } else {
                "aac".to_string()
            }
        }
        "ogg" | "oga" => "vorbis".to_string(),
        "aif" => "aiff".to_string(),
        "wv" => "wavpack".to_string(),
        _ => suffix,
    })
}

fn parse_song(song: &Value, album_artists: &HashMap<String, String>) -> Option<RemoteSong> {
    let flag = |key: &str| song.get(key).and_then(Value::as_bool).unwrap_or(false);
    let kind = text(song, "type");
    if flag("isDir") || flag("isVideo") || matches!(kind.as_deref(), Some("podcast" | "video")) {
        return None;
    }
    let album_id = text(song, "albumId");
    let album_artist = names(song, "albumArtists", "displayAlbumArtist")
        .into_iter()
        .next()
        .or_else(|| {
            album_id
                .as_ref()
                .and_then(|id| album_artists.get(id).cloned())
        })
        .filter(|value| known(value));
    let mut genres: Vec<String> = list(song, "genres")
        .iter()
        .filter_map(|genre| text(genre, "name"))
        .collect();
    if genres.is_empty() {
        genres.extend(text(song, "genre"));
    }
    let isrc = match song.get("isrc") {
        Some(Value::Array(codes)) => codes.first().and_then(Value::as_str).map(str::to_string),
        _ => text(song, "isrc"),
    };
    Some(RemoteSong {
        id: text(song, "id")?,
        title: text(song, "title")?,
        album: text(song, "album").filter(|value| known(value)),
        album_id,
        album_artist,
        artists: names(song, "artists", "artist")
            .into_iter()
            .filter(|value| known(value))
            .collect(),
        genres,
        track_number: positive(song, "track"),
        disc_number: positive(song, "discNumber"),
        year: positive(song, "year"),
        duration: positive(song, "duration").map_or(0, |seconds| seconds.saturating_mul(1000)),
        created: text(song, "created"),
        mbid: text(song, "musicBrainzId"),
        isrc,
        cover_id: text(song, "coverArt"),
        audio_hash: None,
        format: codec_of(song),
        bitrate: positive(song, "bitRate"),
        size: number(song, "size"),
        lufs: song
            .get("replayGain")
            .and_then(|gain| gain.get("trackGain"))
            .and_then(Value::as_f64)
            .map(|gain| (-18.0 - gain) as f32)
            .filter(|lufs| lufs.is_finite()),
    })
}

fn collect_album_artists(albums: &[Value], into: &mut HashMap<String, String>) {
    for album in albums {
        let artist = names(album, "artists", "artist").into_iter().next();
        if let (Some(id), Some(artist)) = (text(album, "id"), artist) {
            into.insert(id, artist);
        }
    }
}

const IPV6_PROBE: Duration = Duration::from_millis(250);
const PROBE_MEMORY: Duration = Duration::from_secs(60);

#[derive(Debug, Default)]
struct Probes(Mutex<HashMap<SocketAddr, (bool, Instant)>>);

impl Probes {
    fn reachable(&self, addr: &SocketAddr, probe: impl Fn(&SocketAddr) -> bool) -> bool {
        let known = self.0.lock().get(addr).copied();
        if let Some((works, at)) = known
            && at.elapsed() < PROBE_MEMORY
        {
            return works;
        }
        let works = probe(addr);
        self.0.lock().insert(*addr, (works, Instant::now()));
        works
    }
}

#[derive(Debug, Default)]
struct PreferIpv6(DefaultResolver, Probes);

fn connection_order(
    found: &[SocketAddr],
    reachable: impl Fn(&SocketAddr) -> bool,
) -> Vec<SocketAddr> {
    let (v6, v4): (Vec<SocketAddr>, Vec<SocketAddr>) = found.iter().partition(|a| a.is_ipv6());
    let v6_first = v4.is_empty() || v6.first().is_some_and(reachable);
    if v6_first {
        [v6, v4].concat()
    } else {
        [v4, v6].concat()
    }
}

impl Resolver for PreferIpv6 {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.0.resolve(uri, config, timeout)?;
        let mut sorted = self.empty();
        for addr in connection_order(&found, |addr| {
            self.1.reachable(addr, |addr| {
                TcpStream::connect_timeout(addr, IPV6_PROBE).is_ok()
            })
        }) {
            sorted.push(addr);
        }
        Ok(sorted)
    }
}

fn agent_with(config: ureq::config::Config) -> Agent {
    Agent::with_parts(config, DefaultConnector::default(), PreferIpv6::default())
}

impl Client {
    fn agent() -> Agent {
        agent_with(
            Agent::config_builder()
                .timeout_connect(Some(Duration::from_secs(5)))
                .timeout_global(Some(Duration::from_secs(120)))
                .build(),
        )
    }

    fn stream_agent() -> Agent {
        agent_with(
            Agent::config_builder()
                .timeout_connect(Some(Duration::from_secs(5)))
                .timeout_recv_body(Some(Duration::from_secs(30)))
                .build(),
        )
    }

    pub fn new(
        url: &str,
        auth: AuthKind,
        username: &str,
        secret: &str,
        info: ServerInfo,
    ) -> Result<Self> {
        Ok(Self {
            agent: Self::agent(),
            stream_agent: Self::stream_agent(),
            base: normalize_url(url)?,
            auth,
            username: username.to_string(),
            secret: secret.to_string(),
            info,
        })
    }

    pub fn connect(url: &str, auth: AuthKind, username: &str, secret: &str) -> Result<Self> {
        let mut client = Self::new(url, auth, username, secret, ServerInfo::default())?;
        client.info = client.discover()?;
        if auth == AuthKind::ApiKey && !client.info.supports("apiKeyAuthentication") {
            bail!("this server does not support api keys, use a username and password");
        }
        let response = client.call("ping", &[])?;
        if auth == AuthKind::ApiKey
            && let Ok(info) = client.call("tokenInfo", &[])
            && let Some(name) = text(&info["tokenInfo"], "username")
        {
            client.username = name;
        }
        client.info.open_subsonic |= response
            .get("openSubsonic")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok(client)
    }

    pub fn connect_with_password(
        url: &str,
        username: &str,
        password: &str,
        allow_plain_password: bool,
    ) -> Result<Self> {
        match Self::connect(url, AuthKind::Token, username, password) {
            Err(e) if Self::wants_other_login(&e) => {
                if !allow_plain_password {
                    bail!(
                        "this server does not support token login. \
                         turn on plain password login to continue"
                    );
                }
                Self::connect(url, AuthKind::Password, username, password)
            }
            other => other,
        }
    }

    fn wants_other_login(error: &anyhow::Error) -> bool {
        error
            .downcast_ref::<ApiError>()
            .is_some_and(|api| matches!(api.code, ERROR_TOKEN_UNSUPPORTED | ERROR_AUTH_UNSUPPORTED))
    }

    pub fn auth(&self) -> AuthKind {
        self.auth
    }

    pub fn url(&self) -> &str {
        &self.base
    }

    pub fn stream_url(&self, id: &str, transcode: Option<(&str, u32)>) -> Result<String> {
        let mut url = url::Url::parse(&format!("{}/rest/stream.view", self.base))
            .map_err(|e| anyhow!("invalid server address: {e}"))?;
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("v", API_VERSION)
                .append_pair("c", CLIENT_NAME);
            for (key, value) in self.credentials() {
                query.append_pair(key, &value);
            }
            query.append_pair("id", id);
            match transcode {
                Some((format, bitrate)) => query
                    .append_pair("format", format)
                    .append_pair("maxBitRate", &bitrate.to_string()),
                None => query.append_pair("format", "raw"),
            };
        }
        Ok(url.to_string())
    }

    fn credentials(&self) -> Vec<(&'static str, String)> {
        match self.auth {
            AuthKind::ApiKey => vec![("apiKey", self.secret.clone())],
            AuthKind::Token => {
                let salt = format!("{:016x}", rand::random::<u64>());
                let token = format!("{:x}", md5::compute(format!("{}{salt}", self.secret)));
                vec![("u", self.username.clone()), ("t", token), ("s", salt)]
            }
            AuthKind::Password => {
                let hex: String = self.secret.bytes().map(|b| format!("{b:02x}")).collect();
                vec![("u", self.username.clone()), ("p", format!("enc:{hex}"))]
            }
        }
    }

    fn request(
        &self,
        endpoint: &str,
        params: &[(&str, &str)],
        authenticate: bool,
    ) -> Result<Value> {
        let mut request = self
            .agent
            .get(format!("{}/rest/{endpoint}.view", self.base))
            .query("v", API_VERSION)
            .query("c", CLIENT_NAME)
            .query("f", "json");
        if authenticate {
            for (key, value) in self.credentials() {
                request = request.query(key, value);
            }
        }
        for (key, value) in params {
            request = request.query(*key, *value);
        }
        let mut response = request.call().map_err(|e| match e {
            ureq::Error::StatusCode(status) => anyhow!("{endpoint} failed with http {status}"),
            ureq::Error::Timeout(_) => anyhow!("{endpoint} timed out"),
            ureq::Error::HostNotFound => anyhow!("server not found"),
            ureq::Error::Io(io) => anyhow!("could not reach the server: {}", io.kind()),
            _ => anyhow!("{endpoint} request failed"),
        })?;
        let mut body: Value = response
            .body_mut()
            .with_config()
            .limit(MAX_RESPONSE_BYTES)
            .read_json()
            .map_err(|_| anyhow!("{endpoint} did not return subsonic json"))?;
        let Some(reply) = body.get_mut("subsonic-response").map(Value::take) else {
            bail!("{endpoint} did not return subsonic json");
        };
        if reply.get("status").and_then(Value::as_str) != Some("ok") {
            let error = reply.get("error").cloned().unwrap_or_default();
            return Err(ApiError {
                code: number(&error, "code").unwrap_or(0),
                message: text(&error, "message").unwrap_or_else(|| "unknown error".to_string()),
            }
            .into());
        }
        Ok(reply)
    }

    fn call(&self, endpoint: &str, params: &[(&str, &str)]) -> Result<Value> {
        self.request(endpoint, params, true)
    }

    fn discover(&self) -> Result<ServerInfo> {
        let reply = match self.request("getOpenSubsonicExtensions", &[], false) {
            Ok(reply) => reply,
            Err(_) => return Ok(ServerInfo::default()),
        };
        let extensions = list(&reply, "openSubsonicExtensions")
            .iter()
            .filter_map(|entry| {
                let versions = list(entry, "versions")
                    .iter()
                    .filter_map(Value::as_i64)
                    .collect();
                Some((text(entry, "name")?, versions))
            })
            .collect();
        Ok(ServerInfo {
            open_subsonic: reply
                .get("openSubsonic")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            extensions,
        })
    }

    pub fn change_marker(&self) -> Marker {
        if let Ok(reply) = self.call("getScanStatus", &[]) {
            let status = &reply["scanStatus"];
            if status.get("scanning").and_then(Value::as_bool) == Some(true) {
                return Marker::Scanning;
            }
            if let Some(last_scan) = text(status, "lastScan") {
                let count = number(status, "count").unwrap_or(-1);
                return Marker::At(format!("scan:{last_scan}:{count}"));
            }
        }
        self.call("getIndexes", &[])
            .ok()
            .and_then(|reply| text(&reply["indexes"], "lastModified"))
            .map_or(Marker::Unknown, |modified| {
                Marker::At(format!("index:{modified}"))
            })
    }

    pub fn stream_open(
        &self,
        id: &str,
        range: Option<(u64, u64)>,
        transcode: Option<(&str, u32)>,
    ) -> Result<StreamResponse> {
        use std::io::Read;
        let mut request = self
            .stream_agent
            .get(format!("{}/rest/stream.view", self.base))
            .query("v", API_VERSION)
            .query("c", CLIENT_NAME);
        for (key, value) in self.credentials() {
            request = request.query(key, value);
        }
        request = request.query("id", id);
        request = match transcode {
            Some((format, bitrate)) => request
                .query("format", format)
                .query("maxBitRate", bitrate.to_string()),
            None => request.query("format", "raw"),
        };
        if let Some((start, end)) = range {
            let value = if end == u64::MAX {
                format!("bytes={start}-")
            } else {
                format!("bytes={start}-{end}")
            };
            request = request.header("Range", value);
        }
        let response = request.call().map_err(|e| match e {
            ureq::Error::StatusCode(status) => anyhow!("stream failed with http {status}"),
            ureq::Error::Timeout(_) => anyhow!("stream timed out"),
            ureq::Error::HostNotFound => anyhow!("server not found"),
            ureq::Error::Io(io) => anyhow!("could not reach the server: {}", io.kind()),
            _ => anyhow!("stream request failed"),
        })?;
        let partial = response.status().as_u16() == 206;
        let content_range = response
            .headers()
            .get("content-range")
            .and_then(|value| value.to_str().ok())
            .and_then(parse_content_range);
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !partial && (content_type.contains("json") || content_type.contains("xml")) {
            bail!("the server sent an error instead of audio");
        }
        if partial {
            let Some((start, total)) = content_range else {
                bail!("the server sent a byte range that could not be read");
            };
            return Ok(StreamResponse {
                start,
                total,
                ranged: true,
                content_type: content_type.clone(),
                reader: Box::new(response.into_body().into_reader()),
            });
        }
        let total = response
            .headers()
            .get("content-length")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok());
        Ok(StreamResponse {
            start: 0,
            total: total.unwrap_or(0),
            ranged: false,
            content_type,
            reader: Box::new(response.into_body().into_reader().take(MAX_STREAM_BYTES)),
        })
    }

    pub fn cover_art(&self, id: &str, size: u32) -> Result<Vec<u8>> {
        use std::io::Read;
        let size = size.to_string();
        let mut request = self
            .agent
            .get(format!("{}/rest/getCoverArt.view", self.base))
            .query("v", API_VERSION)
            .query("c", CLIENT_NAME);
        for (key, value) in self.credentials() {
            request = request.query(key, value);
        }
        let mut response = request
            .query("id", id)
            .query("size", size)
            .call()
            .map_err(|_| anyhow!("getCoverArt failed"))?;
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(MAX_COVER_BYTES)
            .read_to_end(&mut bytes)
            .map_err(|_| anyhow!("getCoverArt was interrupted"))?;
        if matches!(bytes.first(), None | Some(b'{') | Some(b'<')) {
            bail!("the server sent no image");
        }
        Ok(bytes)
    }

    pub fn username(&self) -> Option<&str> {
        Some(self.username.as_str()).filter(|name| !name.is_empty())
    }

    pub fn song_lyrics(
        &self,
        remote_id: &str,
        title: &str,
        artist: &str,
    ) -> Result<Option<(String, bool)>> {
        if self.info.supports("songLyrics")
            && let Ok(reply) = self.call(
                "getLyricsBySongId",
                &[("id", remote_id), ("enhanced", "true")],
            )
            && let entries = list(&reply["lyricsList"], "structuredLyrics")
            && let Some(lyrics) = entries
                .iter()
                .filter(|entry| {
                    !matches!(
                        entry.get("kind").and_then(Value::as_str),
                        Some("translation" | "pronunciation")
                    )
                })
                .find(|entry| {
                    entry.get("synced").and_then(Value::as_bool) == Some(true)
                        && !list(entry, "line").is_empty()
                })
                .or_else(|| entries.first())
        {
            let cue_lines = list(lyrics, "cueLine");
            let lines: Vec<(Option<i64>, String, String)> = list(lyrics, "line")
                .iter()
                .enumerate()
                .map(|(index, line)| {
                    let mut voices = cue_lines
                        .iter()
                        .filter(|cue_line| number(cue_line, "index") == i64::try_from(index).ok());
                    let timed = voices.next().and_then(word_stamped);
                    let background = voices.filter_map(word_stamped).collect::<String>();
                    (
                        number(line, "start"),
                        timed.unwrap_or_else(|| text(line, "value").unwrap_or_default()),
                        background,
                    )
                })
                .collect();
            let synced = lyrics
                .get("synced")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                && lines.iter().all(|(start, _, _)| start.is_some());
            if !lines.is_empty() {
                let content = lines
                    .iter()
                    .map(|(start, value, background)| match (synced, start) {
                        (true, Some(ms)) if background.is_empty() => {
                            format!("[{}]{value}", clock(*ms))
                        }
                        (true, Some(ms)) => {
                            format!("[{}]{value}\n[bg:{background}]", clock(*ms))
                        }
                        _ => value.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                return Ok(Some((content, synced)));
            }
        }
        if artist.is_empty() {
            return Ok(None);
        }
        let reply = self.call("getLyrics", &[("artist", artist), ("title", title)])?;
        Ok(text(&reply["lyrics"], "value").map(|value| (value, false)))
    }

    pub fn juuz_sync(&self, since: i64) -> Result<JuuzDelta> {
        let since = since.to_string();
        let reply = self.call("juuzSync", &[("since", &since)])?;
        let sync = &reply["juuzSync"];
        let token = sync.get("syncToken").and_then(Value::as_i64).unwrap_or(0);
        let songs = sync
            .get("songs")
            .and_then(Value::as_array)
            .map(|songs| {
                songs
                    .iter()
                    .filter_map(|song| parse_song(song, &HashMap::new()))
                    .collect()
            })
            .unwrap_or_default();
        let deleted = sync
            .get("deleted")
            .and_then(Value::as_array)
            .map(|ids| {
                ids.iter()
                    .filter_map(|id| id.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        Ok(JuuzDelta {
            token,
            songs,
            deleted,
        })
    }

    pub fn scrobble(&self, id: &str, started_ms: Option<i64>, submission: bool) -> Result<()> {
        let time = started_ms.map(|ms| ms.to_string());
        let mut params = vec![("id", id)];
        if let Some(time) = &time {
            params.push(("time", time.as_str()));
        }
        params.push(("submission", if submission { "true" } else { "false" }));
        self.call("scrobble", &params).map(|_| ())
    }

    pub fn forwarding_status(&self) -> Option<(Option<bool>, Option<bool>)> {
        if !self.info.derives_song_ids_from_audio() {
            return None;
        }
        let linked = |endpoint: &str, key: &str, supported: bool| {
            if !supported {
                return Some(false);
            }
            self.call(endpoint, &[])
                .ok()
                .and_then(|reply| reply[key].get("linked").and_then(Value::as_bool))
        };
        Some((
            linked(
                "juuzLastfmStatus",
                "juuzLastfm",
                self.info.supports("juuzLastfm"),
            ),
            linked(
                "juuzListenbrainzStatus",
                "juuzListenbrainz",
                self.info.supports("juuzListenbrainz"),
            ),
        ))
    }

    pub fn starred_song_ids(&self) -> Result<HashSet<String>> {
        let reply = self.call("getStarred2", &[])?;
        Ok(list(&reply["starred2"], "song")
            .iter()
            .filter_map(|song| text(song, "id"))
            .collect())
    }

    pub fn set_starred(&self, ids: &[String], starred: bool) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        for batch in ids.chunks(100) {
            let params: Vec<(&str, &str)> = batch.iter().map(|id| ("id", id.as_str())).collect();
            self.call(if starred { "star" } else { "unstar" }, &params)?;
        }
        Ok(())
    }

    pub fn list_playlists(&self) -> Result<Vec<RemotePlaylist>> {
        let reply = self.call("getPlaylists", &[])?;
        Ok(list(&reply["playlists"], "playlist")
            .iter()
            .filter_map(|playlist| {
                Some(RemotePlaylist {
                    id: text(playlist, "id")?,
                    name: text(playlist, "name").unwrap_or_else(|| "Playlist".to_string()),
                    owner: text(playlist, "owner"),
                    readonly: playlist
                        .get("readonly")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    cover_id: text(playlist, "coverArt"),
                    song_count: number(playlist, "songCount").and_then(|n| usize::try_from(n).ok()),
                })
            })
            .collect())
    }

    pub fn playlist_entries(&self, id: &str) -> Result<Vec<String>> {
        let reply = self.call("getPlaylist", &[("id", id)])?;
        Ok(list(&reply["playlist"], "entry")
            .iter()
            .filter_map(|entry| text(entry, "id"))
            .collect())
    }

    pub fn create_playlist(&self, name: &str, songs: &[String]) -> Result<String> {
        const BATCH: usize = 100;
        let (first, rest) = songs.split_at(songs.len().min(BATCH));
        let mut params: Vec<(&str, &str)> = vec![("name", name)];
        params.extend(first.iter().map(|song| ("songId", song.as_str())));
        let reply = self.call("createPlaylist", &params)?;
        let id = match text(&reply["playlist"], "id") {
            Some(id) => id,
            None => {
                let me = self.username().unwrap_or_default();
                self.list_playlists()?
                    .into_iter()
                    .rev()
                    .find(|list| {
                        list.name == name
                            && list
                                .owner
                                .as_deref()
                                .is_none_or(|owner| owner.eq_ignore_ascii_case(me))
                    })
                    .map(|list| list.id)
                    .ok_or_else(|| anyhow!("the server did not report the new playlist"))?
            }
        };
        for batch in rest.chunks(BATCH) {
            self.update_playlist(&id, batch, &[])?;
        }
        Ok(id)
    }

    pub fn update_playlist(&self, id: &str, add: &[String], remove: &[usize]) -> Result<()> {
        let removed: Vec<String> = remove.iter().map(usize::to_string).collect();
        let mut params: Vec<(&str, &str)> = vec![("playlistId", id)];
        params.extend(add.iter().map(|song| ("songIdToAdd", song.as_str())));
        params.extend(
            removed
                .iter()
                .map(|index| ("songIndexToRemove", index.as_str())),
        );
        self.call("updatePlaylist", &params).map(|_| ())
    }

    pub fn list_songs(&self, total: Option<usize>, progress: Progress) -> Result<Listing> {
        if self.info.open_subsonic {
            let listing = self.list_by_search(total, progress)?;
            if !listing.songs.is_empty() {
                return Ok(listing);
            }
        }
        Ok(Listing {
            songs: self.list_by_walking(progress)?,
            complete: true,
        })
    }

    fn search_pages(&self, kind: &str, report: &dyn Fn(usize)) -> Result<(Vec<Value>, bool)> {
        let count_key = format!("{kind}Count");
        let offset_key = format!("{kind}Offset");
        let mut entries = Vec::new();
        let mut seen = HashSet::new();
        let mut complete = true;
        for page_number in 0..MAX_PAGES {
            let offset = entries.len().to_string();
            let size = PAGE_SIZE.to_string();
            let mut params = vec![
                ("query", ""),
                ("artistCount", "0"),
                ("albumCount", "0"),
                ("songCount", "0"),
            ];
            params.retain(|(key, _)| *key != count_key);
            params.push((&count_key, &size));
            params.push((&offset_key, &offset));
            let reply = match self.call("search3", &params) {
                Err(_) if page_number == 0 => return Ok((entries, true)),
                reply => reply?,
            };
            let page = list(&reply["searchResult3"], kind);
            if page.is_empty() {
                return Ok((entries, complete));
            }
            let before = seen.len();
            seen.extend(page.iter().filter_map(|entry| text(entry, "id")));
            if seen.len() == before {
                bail!("the server repeated a page, so the listing is incomplete");
            }
            complete &= seen.len() - before == page.len();
            entries.extend_from_slice(page);
            report(entries.len());
        }
        bail!("the listing did not end")
    }

    fn list_by_search(&self, total: Option<usize>, progress: Progress) -> Result<Listing> {
        let mut album_artists = HashMap::new();
        collect_album_artists(&self.search_pages("album", &|_| {})?.0, &mut album_artists);
        let (entries, complete) = self.search_pages("song", &|fetched| {
            progress(
                total.map(|total| (fetched as f32 / total as f32).min(1.0)),
                fetched,
            )
        })?;
        Ok(Listing {
            songs: entries
                .iter()
                .filter_map(|song| parse_song(song, &album_artists))
                .collect(),
            complete,
        })
    }

    fn list_by_walking(&self, progress: Progress) -> Result<Vec<RemoteSong>> {
        let artists = self.call("getArtists", &[])?;
        let mut albums = Vec::new();
        let mut seen_albums = HashSet::new();
        let artist_total: usize = list(&artists["artists"], "index")
            .iter()
            .map(|index| list(index, "artist").len())
            .sum();
        let mut artists_done = 0;
        for index in list(&artists["artists"], "index") {
            for artist in list(index, "artist") {
                artists_done += 1;
                progress(
                    Some(0.3 * artists_done as f32 / artist_total.max(1) as f32),
                    0,
                );
                let Some(id) = text(artist, "id") else {
                    continue;
                };
                let reply = self.call("getArtist", &[("id", &id)])?;
                for album in list(&reply["artist"], "album") {
                    if let Some(album_id) = text(album, "id")
                        && seen_albums.insert(album_id.clone())
                    {
                        albums.push(album_id);
                    }
                }
            }
        }
        let mut songs = Vec::new();
        let album_total = albums.len();
        for (done, album_id) in albums.into_iter().enumerate() {
            progress(
                Some(0.3 + 0.7 * done as f32 / album_total.max(1) as f32),
                songs.len(),
            );
            let reply = self.call("getAlbum", &[("id", &album_id)])?;
            let album = &reply["album"];
            let mut album_artists = HashMap::new();
            collect_album_artists(std::slice::from_ref(album), &mut album_artists);
            songs.extend(list(album, "song").iter().filter_map(|song| {
                let mut parsed = parse_song(song, &album_artists)?;
                if parsed.album_artist.is_none() {
                    parsed.album_artist = album_artists.get(&album_id).cloned();
                }
                Some(parsed)
            }));
        }
        Ok(songs)
    }
}

#[cfg(test)]
pub mod mock {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    pub struct MockServer {
        pub url: String,
        pub requests: Arc<Mutex<Vec<String>>>,
    }

    impl MockServer {
        pub fn start(reply: impl Fn(&str, &str) -> String + Send + 'static) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let requests = Arc::new(Mutex::new(Vec::new()));
            let log = requests.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut reader = BufReader::new(stream);
                    let mut first = String::new();
                    if reader.read_line(&mut first).is_err() {
                        continue;
                    }
                    let mut line = String::new();
                    while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                        line.clear();
                    }
                    let target = first.split_whitespace().nth(1).unwrap_or_default();
                    let (path, query) = target.split_once('?').unwrap_or((target, ""));
                    let endpoint = path.trim_start_matches("/rest/").trim_end_matches(".view");
                    log.lock().unwrap().push(target.to_string());
                    let body = reply(endpoint, query);
                    let _ = write!(
                        reader.get_mut(),
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
            });
            Self { url, requests }
        }
    }

    pub fn ok(body: &str) -> String {
        let separator = if body.is_empty() { "" } else { "," };
        format!(r#"{{"subsonic-response":{{"status":"ok"{separator}{body}}}}}"#)
    }

    pub fn failed(code: i64) -> String {
        format!(
            r#"{{"subsonic-response":{{"status":"failed","error":{{"code":{code},"message":"no"}}}}}}"#
        )
    }

    pub fn param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value)
    }
}

#[cfg(test)]
mod tests {
    use super::mock::{MockServer, failed, ok, param};
    use super::*;

    #[test]
    fn ipv6_is_probed_once_and_then_remembered() {
        let probes = Probes::default();
        let v6: SocketAddr = "[2001:db8::1]:443".parse().unwrap();
        let calls = std::cell::Cell::new(0);
        let probe = |_: &SocketAddr| {
            calls.set(calls.get() + 1);
            false
        };

        assert!(!probes.reachable(&v6, probe));
        assert!(!probes.reachable(&v6, probe));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn ipv6_goes_first_only_when_it_actually_connects() {
        let v4: SocketAddr = "192.0.2.1:443".parse().unwrap();
        let v6: SocketAddr = "[2001:db8::1]:443".parse().unwrap();
        assert_eq!(connection_order(&[v4, v6], |_| true), [v6, v4]);
        assert_eq!(connection_order(&[v6, v4], |_| false), [v4, v6]);
        assert_eq!(connection_order(&[v6], |_| false), [v6]);
    }

    fn classic(endpoint: &str, query: &str) -> String {
        match endpoint {
            "getOpenSubsonicExtensions" => failed(0),
            "ping" => ok(""),
            "getArtists" => ok(r#""artists":{"index":[{"artist":[{"id":1},{"id":"2"}]}]}"#),
            "getArtist" => ok(r#""artist":{"album":[{"id":"al"}]}"#),
            "getAlbum" if param(query, "id") == Some("al") => {
                ok(r#""album":{"id":"al","artist":"Various","song":[
                    {"id":7,"isDir":false,"title":"One","artist":"A, B & C","album":"Dawn","albumId":"al","duration":180,"suffix":"m4a","bitRate":900,"genre":"Pop"},
                    {"id":"dir","isDir":true,"title":"Folder"},
                    {"id":"video","isDir":false,"isVideo":true,"title":"Clip"}]}"#)
            }
            _ => failed(70),
        }
    }

    #[test]
    fn replay_gain_becomes_the_same_loudness_local_tags_give() {
        let song = serde_json::json!({
            "id": "1", "title": "A",
            "replayGain": {"trackGain": -3.5, "albumGain": -2.0}
        });
        let parsed = parse_song(&song, &HashMap::new()).unwrap();
        assert_eq!(parsed.lufs, Some(-14.5));
        let plain = serde_json::json!({"id": "2", "title": "B"});
        assert_eq!(parse_song(&plain, &HashMap::new()).unwrap().lufs, None);
    }

    #[test]
    fn a_classic_server_is_walked_and_artist_strings_are_not_split() {
        let server = MockServer::start(classic);
        let client = Client::connect(&server.url, AuthKind::Token, "me", "secret").unwrap();
        assert!(!client.info.open_subsonic);

        let songs = client.list_songs(None, &|_, _| {}).unwrap().songs;

        assert_eq!(songs.len(), 1);
        let song = &songs[0];
        assert_eq!((song.id.as_str(), song.duration), ("7", 180_000));
        assert_eq!(song.artists, ["A, B & C"]);
        assert_eq!(song.album_artist.as_deref(), Some("Various"));
        assert_eq!(song.format.as_deref(), Some("alac"));
        assert_eq!(song.genres, ["Pop"]);
    }

    #[test]
    fn token_login_uses_a_new_salt_and_never_sends_the_password() {
        let server = MockServer::start(classic);
        let client = Client::connect(&server.url, AuthKind::Token, "me", "hunter2pass").unwrap();
        client.call("ping", &[]).unwrap();

        let requests = server.requests.lock().unwrap();
        let pings: Vec<_> = requests.iter().filter(|r| r.contains("ping")).collect();
        let salts: HashSet<_> = pings.iter().filter_map(|r| param(r, "s")).collect();
        assert_eq!(salts.len(), 2);
        assert!(requests.iter().all(|r| !r.contains("hunter2pass")));
        let salt = param(pings[0], "s").unwrap();
        let expected = format!("{:x}", md5::compute(format!("hunter2pass{salt}")));
        assert_eq!(param(pings[0], "t"), Some(expected.as_str()));
        assert!(requests[0].contains("getOpenSubsonicExtensions"));
        assert!(!requests[0].contains("&u="));
    }

    #[test]
    fn plain_password_login_needs_permission() {
        let reply = |endpoint: &str, query: &str| match endpoint {
            "ping" if param(query, "p").is_some() => ok(""),
            "ping" => failed(41),
            _ => failed(0),
        };
        let server = MockServer::start(reply);
        let denied = Client::connect_with_password(&server.url, "me", "pw", false);
        assert!(denied.err().unwrap().to_string().contains("plain password"));
        assert!(
            server
                .requests
                .lock()
                .unwrap()
                .iter()
                .all(|r| param(r, "p").is_none())
        );

        let allowed = Client::connect_with_password(&server.url, "me", "pw", true).unwrap();
        assert_eq!(allowed.auth(), AuthKind::Password);
    }

    #[test]
    fn a_wrong_password_never_falls_back_to_plain_login() {
        let server = MockServer::start(|endpoint, _| match endpoint {
            "ping" => failed(40),
            _ => failed(0),
        });
        assert!(Client::connect_with_password(&server.url, "me", "pw", true).is_err());
        assert!(
            server
                .requests
                .lock()
                .unwrap()
                .iter()
                .all(|r| !r.contains("&p="))
        );
    }

    fn open(endpoint: &str, query: &str) -> String {
        match endpoint {
            "getOpenSubsonicExtensions" => ok(
                r#""openSubsonic":true,"openSubsonicExtensions":[{"name":"apiKeyAuthentication","versions":[1]}]"#,
            ),
            "ping" => ok(r#""openSubsonic":true"#),
            "search3" => {
                let page = |key: &str| {
                    param(query, key)
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0)
                };
                if page("songCount") > 0 {
                    let offset = page("songOffset");
                    let songs: Vec<String> = (offset..5.min(offset + 2))
                        .map(|i| {
                            format!(
                                r#"{{"id":"s{i}","title":"T{i}","albumId":"al","artists":[{{"name":"A"}},{{"name":"B"}}],"isrc":["AA{i}"]}}"#
                            )
                        })
                        .collect();
                    ok(&format!(
                        r#""searchResult3":{{"song":[{}]}}"#,
                        songs.join(",")
                    ))
                } else if page("albumOffset") == 0 {
                    ok(r#""searchResult3":{"album":[{"id":"al","artist":"Band"}]}"#)
                } else {
                    ok(r#""searchResult3":{}"#)
                }
            }
            _ => failed(70),
        }
    }

    #[test]
    fn search_paging_continues_past_pages_the_server_capped() {
        let server = MockServer::start(open);
        let client = Client::connect(&server.url, AuthKind::ApiKey, "", "key123").unwrap();

        let listing = client.list_songs(None, &|_, _| {}).unwrap();
        assert!(listing.complete);
        let songs = listing.songs;

        assert_eq!(songs.len(), 5);
        assert_eq!(songs[4].artists, ["A", "B"]);
        assert_eq!(songs[4].album_artist.as_deref(), Some("Band"));
        assert_eq!(songs[4].isrc.as_deref(), Some("AA4"));
        let requests = server.requests.lock().unwrap();
        assert!(
            requests
                .iter()
                .filter(|r| r.contains("search3"))
                .all(|r| r.contains("apiKey=key123") && !r.contains("&u="))
        );
    }

    #[test]
    fn a_server_that_ignores_the_offset_fails_the_listing() {
        let server = MockServer::start(|endpoint, _| match endpoint {
            "getOpenSubsonicExtensions" => ok(r#""openSubsonic":true"#),
            "ping" => ok(""),
            "search3" => {
                ok(r#""searchResult3":{"album":[{"id":"a"}],"song":[{"id":"s","title":"t"}]}"#)
            }
            _ => failed(70),
        });
        let client = Client::connect(&server.url, AuthKind::Token, "me", "pw").unwrap();
        assert!(client.list_songs(None, &|_, _| {}).is_err());
    }

    #[test]
    fn overlapping_pages_mark_the_listing_incomplete() {
        let server = MockServer::start(|endpoint, query| match endpoint {
            "getOpenSubsonicExtensions" => ok(r#""openSubsonic":true"#),
            "ping" => ok(""),
            "search3" => {
                let ids: &[&str] = match (param(query, "songCount"), param(query, "songOffset")) {
                    (Some("500"), Some("0")) => &["a", "b"],
                    (Some("500"), Some("2")) => &["b", "c"],
                    _ => &[],
                };
                let songs: Vec<String> = ids
                    .iter()
                    .map(|id| format!(r#"{{"id":"{id}","title":"t"}}"#))
                    .collect();
                ok(&format!(
                    r#""searchResult3":{{"song":[{}]}}"#,
                    songs.join(",")
                ))
            }
            _ => failed(70),
        });
        let client = Client::connect(&server.url, AuthKind::Token, "me", "pw").unwrap();
        assert!(!client.list_songs(None, &|_, _| {}).unwrap().complete);
    }

    #[test]
    fn a_server_rejecting_the_empty_search_is_walked_instead() {
        let server = MockServer::start(|endpoint, query| match endpoint {
            "getOpenSubsonicExtensions" => ok(r#""openSubsonic":true"#),
            "search3" => failed(10),
            other => classic(other, query),
        });
        let client = Client::connect(&server.url, AuthKind::Token, "me", "pw").unwrap();
        assert!(client.info.open_subsonic);
        assert_eq!(client.list_songs(None, &|_, _| {}).unwrap().songs.len(), 1);
    }

    #[test]
    fn unknown_placeholders_count_as_missing_tags() {
        let song = serde_json::json!({
            "id": "1", "title": "T", "album": "[Unknown Album]", "artist": "[Unknown Artist]",
        });
        let parsed = parse_song(&song, &HashMap::new()).unwrap();
        assert_eq!(parsed.album, None);
        assert!(parsed.artists.is_empty());
    }

    #[test]
    fn derived_song_ids_have_the_shape_of_server_ids_and_change_with_either_input() {
        let id = juuz_song_id("00ff", "album");
        assert_eq!(id.len(), 24);
        assert!(id.as_bytes()[0].is_ascii_lowercase());
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase())
        );
        assert_eq!(id, juuz_song_id("00ff", "album"));
        assert_ne!(id, juuz_song_id("00fe", "album"));
        assert_ne!(id, juuz_song_id("00ff", "other"));
        assert!(is_juuz_song_id("00ff", "album", &id));
        assert!(!is_juuz_song_id("00fe", "album", &id));
        assert!(!is_juuz_song_id("00ff", "album", "short"));
    }

    #[test]
    fn progress_reports_each_page_against_the_announced_total() {
        let server = MockServer::start(open);
        let client = Client::connect(&server.url, AuthKind::ApiKey, "", "key123").unwrap();
        let seen = std::cell::RefCell::new(Vec::new());

        client
            .list_songs(Some(5), &|ratio, songs| {
                seen.borrow_mut().push((ratio, songs))
            })
            .unwrap();

        let seen = seen.into_inner();
        assert_eq!(seen.first(), Some(&(Some(0.4), 2)));
        assert_eq!(seen.last(), Some(&(Some(1.0), 5)));
        assert!(seen.windows(2).all(|pair| pair[0].1 < pair[1].1));
    }

    #[test]
    fn the_song_count_comes_from_the_scan_marker() {
        assert_eq!(
            Marker::At("scan:2026-01-01:7759".into()).song_count(),
            Some(7759)
        );
        assert_eq!(Marker::At("scan:2026-01-01:-1".into()).song_count(), None);
        assert_eq!(Marker::At("index:123".into()).song_count(), None);
        assert_eq!(Marker::Scanning.song_count(), None);
    }

    #[test]
    fn cover_art_returns_image_bytes_and_rejects_error_replies() {
        let server = MockServer::start(|endpoint, query| match (endpoint, param(query, "id")) {
            ("getOpenSubsonicExtensions", _) => failed(0),
            ("ping", _) => ok(""),
            ("getCoverArt", Some("good")) => "GIF89afake-image".to_string(),
            ("getCoverArt", _) => failed(70),
            _ => failed(70),
        });
        let client = Client::connect(&server.url, AuthKind::Token, "me", "pw").unwrap();

        assert_eq!(client.cover_art("good", 600).unwrap(), b"GIF89afake-image");
        assert!(client.cover_art("missing", 600).is_err());
        let requests = server.requests.lock().unwrap();
        let asked = requests.iter().find(|r| r.contains("getCoverArt")).unwrap();
        assert_eq!(param(asked, "size"), Some("600"));
        assert!(!asked.contains("pw"));
    }

    #[test]
    fn server_lyrics_become_lrc_when_synced_and_plain_text_otherwise() {
        let server = MockServer::start(|endpoint, query| match endpoint {
            "getOpenSubsonicExtensions" => ok(
                r#""openSubsonic":true,"openSubsonicExtensions":[{"name":"songLyrics","versions":[1]}]"#,
            ),
            "ping" => ok(r#""openSubsonic":true"#),
            "getLyricsBySongId" if param(query, "id") == Some("synced") => ok(
                r#""lyricsList":{"structuredLyrics":[{"synced":true,"line":[{"start":1500,"value":"hello"},{"start":65230,"value":"world"}]}]}"#,
            ),
            "getLyricsBySongId" => ok(
                r#""lyricsList":{"structuredLyrics":[{"synced":false,"line":[{"value":"one"},{"value":"two"}]}]}"#,
            ),
            "getLyrics" => ok(r#""lyrics":{"value":"classic text"}"#),
            _ => failed(70),
        });
        let client = Client::connect(&server.url, AuthKind::Token, "me", "pw").unwrap();

        let synced = client.song_lyrics("synced", "t", "a").unwrap().unwrap();
        assert_eq!(
            synced,
            ("[00:01.50]hello\n[01:05.23]world".to_string(), true)
        );
        assert_eq!(
            client.song_lyrics("plain", "t", "a").unwrap().unwrap(),
            ("one\ntwo".to_string(), false)
        );
        let classic = Client::new(
            &server.url,
            AuthKind::Token,
            "me",
            "pw",
            ServerInfo::default(),
        )
        .unwrap();
        assert_eq!(
            classic.song_lyrics("x", "t", "a").unwrap().unwrap(),
            ("classic text".to_string(), false)
        );
    }

    #[test]
    fn word_cues_become_word_stamped_lrc() {
        let server = MockServer::start(|endpoint, query| match endpoint {
            "getOpenSubsonicExtensions" => ok(
                r#""openSubsonic":true,"openSubsonicExtensions":[{"name":"songLyrics","versions":[1,2]}]"#,
            ),
            "ping" => ok(r#""openSubsonic":true"#),
            "getLyricsBySongId" if param(query, "enhanced") == Some("true") => ok(
                r#""lyricsList":{"structuredLyrics":[{"kind":"main","synced":true,"line":[{"start":1000,"value":"hello world"}],"cueLine":[{"index":0,"start":1000,"value":"hello world","cue":[{"start":1000,"end":1400,"value":"hel","byteStart":0,"byteEnd":2},{"start":1400,"end":1800,"value":"lo","byteStart":3,"byteEnd":4},{"start":1800,"end":2200,"value":"world","byteStart":6,"byteEnd":10}]}]}]}"#,
            ),
            _ => failed(70),
        });
        let client = Client::connect(&server.url, AuthKind::Token, "me", "pw").unwrap();

        let (content, synced) = client.song_lyrics("x", "t", "a").unwrap().unwrap();
        assert!(synced);
        assert_eq!(
            content,
            "[00:01.00]<00:01.00>hel<00:01.40>lo <00:01.80>world<00:02.20>"
        );
    }

    #[test]
    fn scrobbles_carry_the_start_time_and_mark_now_playing_apart() {
        let server = MockServer::start(|endpoint, _| match endpoint {
            "getOpenSubsonicExtensions" => failed(0),
            "ping" => ok(""),
            "scrobble" => ok(""),
            _ => failed(70),
        });
        let client = Client::connect(&server.url, AuthKind::Token, "me", "pw").unwrap();

        client.scrobble("song-1", None, false).unwrap();
        client
            .scrobble("song-1", Some(1_700_000_000_000), true)
            .unwrap();

        let requests = server.requests.lock().unwrap();
        let sent: Vec<&String> = requests.iter().filter(|r| r.contains("scrobble")).collect();
        assert_eq!(param(sent[0], "submission"), Some("false"));
        assert_eq!(param(sent[0], "time"), None);
        assert_eq!(param(sent[1], "submission"), Some("true"));
        assert_eq!(param(sent[1], "time"), Some("1700000000000"));
        assert_eq!(param(sent[1], "id"), Some("song-1"));
    }

    #[test]
    fn urls_are_normalized_and_credentials_in_them_rejected() {
        assert_eq!(
            normalize_url("music.example.com/rest/").unwrap(),
            "https://music.example.com"
        );
        assert_eq!(
            normalize_url("http://10.0.0.2:4533/sub").unwrap(),
            "http://10.0.0.2:4533/sub"
        );
        assert!(normalize_url("https://me:pw@host").is_err());
        assert!(normalize_url("ftp://host").is_err());
    }
}
