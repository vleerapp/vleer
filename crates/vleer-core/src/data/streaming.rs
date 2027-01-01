use crate::data::config::QualitySetting;
use crate::data::db::Database;
use crate::data::models::{Cuid, RemoteChoice};
use crate::data::subsonic::{AuthKind, Client, ServerInfo, StreamResponse, looks_like_error_body};
use crate::data::sync::load_secret;
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::{Condvar, Mutex};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tracing::{debug, warn};

pub(crate) const BLOCK: u64 = 64 * 1024;
const FIRST_CHUNK_BLOCKS: u64 = 4;
const CHUNK_BLOCKS: u64 = 32;
const JUMP_BLOCKS: u64 = 1;
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const RETRIES: u32 = 5;
const OPEN_ATTEMPTS: u32 = 3;
const LOSSLESS: [&str; 7] = ["flac", "alac", "wav", "aiff", "ape", "wavpack", "musepack"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamQuality {
    pub format: String,
    pub bitrate: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioInfo {
    pub format: Option<String>,
    pub bitrate: Option<i32>,
    pub transcoded: bool,
    pub signal: Option<Signal>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signal {
    pub sample_rate: u32,
    pub bit_depth: Option<u8>,
}

impl AudioInfo {
    pub fn quality(&self) -> Option<String> {
        let lossless = self
            .format
            .as_deref()
            .is_some_and(|format| LOSSLESS.contains(&format));
        if let Some(signal) = self.signal.filter(|_| lossless) {
            let rate = format!("{} kHz", f64::from(signal.sample_rate) / 1000.0);
            return Some(match signal.bit_depth {
                Some(bits) => format!("{bits}-bit / {rate}"),
                None => rate,
            });
        }
        self.bitrate
            .filter(|bitrate| *bitrate > 0)
            .map(|bitrate| format!("{bitrate} kbps"))
    }
}

pub(crate) struct State {
    pub(crate) have: Vec<bool>,
    pub(crate) wanted: usize,
    pub(crate) failed: Option<String>,
    pub(crate) closed: bool,
}

type CompleteHook = Box<dyn FnOnce(PathBuf) + Send>;

#[derive(Clone)]
pub(crate) enum Origin {
    Http(Box<HttpSource>),
    #[cfg(apple_playback)]
    Apple(Arc<crate::data::apple_stream::AppleSource>),
}

#[derive(Clone)]
pub(crate) enum HttpSource {
    Subsonic {
        client: Client,
        remote_id: String,
        quality: Option<StreamQuality>,
    },
    #[cfg(apple_playback)]
    AppleUpload { remote_id: String, url: String },
}

impl HttpSource {
    fn open(&self, start: u64, end: u64) -> Result<StreamResponse> {
        match self {
            Self::Subsonic {
                client,
                remote_id,
                quality,
            } => {
                let transcode = quality
                    .as_ref()
                    .map(|quality| (quality.format.as_str(), quality.bitrate));
                client.stream_open(remote_id, Some((start, end)), transcode)
            }
            #[cfg(apple_playback)]
            Self::AppleUpload { url, .. } => {
                crate::data::apple_stream::open_upload(url, start, end)
            }
        }
    }

    fn remote_id(&self) -> &str {
        match self {
            Self::Subsonic { remote_id, .. } => remote_id,
            #[cfg(apple_playback)]
            Self::AppleUpload { remote_id, .. } => remote_id,
        }
    }
}

pub(crate) struct Shared {
    pub(crate) origin: Option<Origin>,
    pub(crate) path: PathBuf,
    pub(crate) file: Mutex<File>,
    pub(crate) len: u64,

    pub(crate) format: Option<&'static str>,
    pub(crate) state: Mutex<State>,
    pub(crate) cv: Condvar,
    pub(crate) hook: Mutex<Option<CompleteHook>>,
    pub(crate) broken: Arc<AtomicBool>,
}

impl Shared {
    pub(crate) fn finished(self: &Arc<Self>) {
        if !self.state.lock().have.iter().all(|have| *have) {
            return;
        }
        if let Some(hook) = self.hook.lock().take() {
            let keep = self.clone();
            std::thread::spawn(move || {
                hook(keep.path.clone());
                drop(keep);
            });
        }
    }

    fn ready_blocks(&self) -> usize {
        self.state.lock().have.iter().filter(|have| **have).count()
    }

    pub(crate) fn fail(&self, message: String) {
        self.state.lock().failed = Some(message);
        self.broken.store(true, Ordering::SeqCst);
        self.cv.notify_all();
    }

    #[cfg(apple_playback)]
    pub(crate) fn mark_ready(&self, block: usize) {
        let mut state = self.state.lock();
        if let Some(have) = state.have.get_mut(block) {
            *have = true;
        }
        drop(state);
        self.cv.notify_all();
    }

    pub(crate) fn write_raw(&self, offset: u64, data: &[u8]) -> Result<()> {
        let mut file = self.file.lock();
        file.seek(SeekFrom::Start(offset))?;
        file.write_all(data)?;
        Ok(())
    }

    pub(crate) fn write_at(&self, offset: u64, data: &[u8], covered_from: u64) -> Result<()> {
        self.write_raw(offset, data)?;
        let end = offset + data.len() as u64;
        let mut state = self.state.lock();
        for block in 0..state.have.len() {
            let from = block as u64 * BLOCK;
            let to = (from + BLOCK).min(self.len);
            if !state.have[block] && from >= covered_from && to <= end {
                state.have[block] = true;
            }
        }
        drop(state);
        self.cv.notify_all();
        Ok(())
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub struct RemoteReader {
    shared: Arc<Shared>,
    pos: u64,
}

impl RemoteReader {
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        self.shared.len
    }

    pub fn fork(&self) -> RemoteReader {
        RemoteReader {
            shared: self.shared.clone(),
            pos: 0,
        }
    }

    pub(crate) fn format(&self) -> Option<&'static str> {
        self.shared.format
    }

    pub fn failed(&self) -> bool {
        self.shared.state.lock().failed.is_some()
    }

    pub fn broken(&self) -> Arc<AtomicBool> {
        self.shared.broken.clone()
    }

    pub fn handle(&self) -> RemoteHandle {
        RemoteHandle {
            shared: self.shared.clone(),
        }
    }

    pub fn prefetcher(&self) -> Prefetcher {
        Prefetcher {
            shared: Arc::downgrade(&self.shared),
        }
    }

    #[cfg(apple_playback)]
    pub(crate) fn from_shared(shared: Arc<Shared>) -> RemoteReader {
        RemoteReader { shared, pos: 0 }
    }
}

#[derive(Clone)]
pub struct Prefetcher {
    shared: std::sync::Weak<Shared>,
}

impl Prefetcher {
    pub fn fetch(&self, from: u64, to: u64) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        let Some(origin) = shared.origin.clone() else {
            return;
        };
        let to = to.min(shared.len.saturating_sub(1));
        if from > to {
            return;
        }
        let first = (from / BLOCK) as usize;
        let last = (to / BLOCK) as usize;
        {
            let state = shared.state.lock();
            if state.closed || (first..=last).all(|block| state.have[block]) {
                return;
            }
        }
        let start = first as u64 * BLOCK;
        let end = ((last as u64 + 1) * BLOCK).min(shared.len) - 1;
        #[cfg_attr(not(apple_playback), allow(clippy::infallible_destructuring_match))]
        let source = match origin {
            Origin::Http(source) => source,
            #[cfg(apple_playback)]
            Origin::Apple(source) => {
                source.prefetch(&shared, first, last);
                return;
            }
        };
        let spawned = std::thread::Builder::new()
            .name("stream-prefetch".into())
            .spawn(move || {
                if let Ok(mut response) = source.open(start, end)
                    && response.ranged
                    && response.total == shared.len
                {
                    let _ = pump(&shared, &mut response.reader, 0, response.start, None);
                }
            });
        if let Err(error) = spawned {
            debug!("could not start a prefetch: {error}");
        }
    }
}

#[derive(Clone)]
pub struct RemoteHandle {
    shared: Arc<Shared>,
}

impl RemoteHandle {
    pub fn on_complete(&self, hook: impl FnOnce(PathBuf) + Send + 'static) {
        *self.shared.hook.lock() = Some(Box::new(hook));
        self.shared.finished();
    }
}

impl Drop for RemoteReader {
    fn drop(&mut self) {
        if Arc::strong_count(&self.shared) <= 2 {
            self.shared.state.lock().closed = true;
            self.shared.cv.notify_all();
        }
    }
}

impl Read for RemoteReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.pos >= self.shared.len {
            return Ok(0);
        }
        let block = (self.pos / BLOCK) as usize;
        let readable_end = {
            let mut state = self.shared.state.lock();
            let deadline = Instant::now() + READ_TIMEOUT;
            let wait_start = Instant::now();
            loop {
                if state.have[block] {
                    break;
                }
                if let Some(message) = &state.failed {
                    return Err(io::Error::other(message.clone()));
                }
                if state.closed {
                    return Err(io::Error::other("the stream was closed"));
                }
                state.wanted = block;
                self.shared.cv.notify_all();
                if self.shared.cv.wait_until(&mut state, deadline).timed_out() && !state.have[block]
                {
                    debug!("remote read of block {block} timed out, marking the stream broken");
                    self.shared.broken.store(true, Ordering::SeqCst);
                    return Err(io::ErrorKind::TimedOut.into());
                }
            }
            let waited = wait_start.elapsed();
            if waited > Duration::from_millis(50) {
                debug!("remote read of block {block} waited {waited:?}");
            }
            let mut last = block;
            while last + 1 < state.have.len() && state.have[last + 1] {
                last += 1;
            }
            ((last as u64 + 1) * BLOCK).min(self.shared.len)
        };
        let wanted = (buf.len() as u64).min(readable_end - self.pos) as usize;
        let mut file = self.shared.file.lock();
        file.seek(SeekFrom::Start(self.pos))?;
        let got = file.read(&mut buf[..wanted])?;
        self.pos += got as u64;
        Ok(got)
    }
}

impl Seek for RemoteReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::End(offset) => self.shared.len as i128 + offset as i128,
            SeekFrom::Current(offset) => self.pos as i128 + offset as i128,
        };
        if target < 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.pos = (target as u64).min(self.shared.len);
        let mut state = self.shared.state.lock();
        state.wanted = (self.pos / BLOCK) as usize;
        drop(state);
        self.shared.cv.notify_all();
        debug!("remote seek to {}", self.pos);
        Ok(self.pos)
    }
}

pub(crate) fn cache_dir() -> Result<PathBuf> {
    let dir = crate::paths::cache_dir()
        .context("no cache directory")?
        .join("stream");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

pub fn sweep_cache() {
    let Ok(dir) = cache_dir() else {
        return;
    };
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.path().extension().is_some_and(|ext| ext == "part") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn wanted_elsewhere(shared: &Shared, from: u64, to: u64) -> bool {
    let state = shared.state.lock();
    let wanted = state.wanted;
    if state.have.get(wanted).copied().unwrap_or(true) {
        return false;
    }
    let at = wanted as u64 * BLOCK;
    at < from || at > to
}

fn pump(
    shared: &Shared,
    reader: &mut dyn Read,
    mut skip: u64,
    mut pos: u64,
    window: Option<(u64, u64)>,
) -> Result<bool> {
    let run_start = pos;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if shared.state.lock().closed {
            return Ok(false);
        }
        if let Some((from, to)) = window
            && wanted_elsewhere(shared, from, to)
        {
            return Ok(true);
        }
        let n = reader
            .read(&mut buf)
            .map_err(|_| anyhow!("the stream was interrupted"))?;
        if n == 0 {
            return Ok(false);
        }
        if skip > 0 {
            let skipped = skip.min(n as u64) as usize;
            skip -= skipped as u64;
            if skipped == n {
                continue;
            }
            shared.write_at(pos, &buf[skipped..n], run_start)?;
            pos += (n - skipped) as u64;
            continue;
        }
        shared.write_at(pos, &buf[..n], run_start)?;
        pos += n as u64;
    }
}

fn fetch_loop(shared: Arc<Shared>, source: HttpSource) {
    let mut failures = 0u32;
    let mut sequential_from = FIRST_CHUNK_BLOCKS as usize;
    loop {
        let missing = {
            let state = shared.state.lock();
            if state.closed {
                return;
            }
            let count = state.have.len();
            let from = state.wanted.min(count.saturating_sub(1));
            (from..count).chain(0..from).find(|b| !state.have[*b])
        };
        let Some(block) = missing else {
            shared.finished();
            return;
        };
        let start = block as u64 * BLOCK;
        let blocks = if block == sequential_from {
            CHUNK_BLOCKS
        } else {
            JUMP_BLOCKS
        };
        let end = (start + blocks * BLOCK).min(shared.len) - 1;
        sequential_from = block + blocks as usize;
        let fetch_start = Instant::now();
        let before = shared.ready_blocks();
        let outcome = source.open(start, end).and_then(|mut response| {
            if response.total != shared.len {
                bail!("the server changed the length of the song while streaming");
            }
            let skip = if response.ranged { 0 } else { start };
            pump(
                &shared,
                &mut response.reader,
                skip,
                start,
                Some((start, end)),
            )
        });
        if shared.state.lock().closed {
            return;
        }
        if matches!(outcome, Ok(true)) {
            debug!("fetch from block {block} left for a jump");
            failures = 0;
            continue;
        }
        if shared.ready_blocks() > before {
            debug!("fetched from block {block} in {:?}", fetch_start.elapsed());
            failures = 0;
            continue;
        }
        failures += 1;
        let message = outcome.err().map_or_else(
            || "the server returned too little audio".to_string(),
            |e| e.to_string(),
        );
        if failures >= RETRIES {
            warn!("stream of {} failed: {message}", source.remote_id());
            shared.fail(message);
            return;
        }
        std::thread::sleep(Duration::from_millis(400 * failures as u64));
    }
}

pub fn start_stream(
    client: Client,
    remote_id: &str,
    quality: Option<StreamQuality>,
) -> Result<RemoteReader> {
    start_http(HttpSource::Subsonic {
        client,
        remote_id: remote_id.to_string(),
        quality,
    })
}

#[cfg(apple_playback)]
pub(crate) fn start_upload_stream(remote_id: &str, url: String) -> Result<RemoteReader> {
    start_http(HttpSource::AppleUpload {
        remote_id: remote_id.to_string(),
        url,
    })
}

fn start_http(source: HttpSource) -> Result<RemoteReader> {
    let started = Instant::now();
    let mut response = source.open(0, BLOCK * FIRST_CHUNK_BLOCKS - 1)?;
    if response.total == 0 {
        let mut data = Vec::new();
        response
            .reader
            .read_to_end(&mut data)
            .map_err(|_| anyhow!("the stream was interrupted"))?;
        if looks_like_error_body(data.len() as u64, data.first().copied()) {
            bail!("the server sent an error instead of audio");
        }
        response.total = data.len() as u64;
        response.reader = Box::new(io::Cursor::new(data));
    }
    let total = response.total;
    if total == 0 {
        bail!("the server sent no audio");
    }
    let path = cache_dir()?.join(format!("{}.part", Cuid::new()));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.set_len(total)?;
    let blocks = total.div_ceil(BLOCK) as usize;
    let origin = response
        .ranged
        .then(|| Origin::Http(Box::new(source.clone())));
    let format = match source {
        HttpSource::Subsonic { .. } => None,
        #[cfg(apple_playback)]
        HttpSource::AppleUpload { .. } if response.content_type.contains("mpeg") => Some("mp3"),
        #[cfg(apple_playback)]
        HttpSource::AppleUpload { .. } => Some("aac"),
    };
    let shared = Arc::new(Shared {
        origin,
        path,
        file: Mutex::new(file),
        len: total,
        format,
        state: Mutex::new(State {
            have: vec![false; blocks],
            wanted: 0,
            failed: None,
            closed: false,
        }),
        cv: Condvar::new(),
        hook: Mutex::new(None),
        broken: Arc::default(),
    });
    let target = (BLOCK * FIRST_CHUNK_BLOCKS).min(total);
    let mut pos = 0u64;
    {
        let mut buf = vec![0u8; 64 * 1024];
        while pos < target {
            let want = (target - pos).min(buf.len() as u64) as usize;
            let n = response
                .reader
                .read(&mut buf[..want])
                .map_err(|_| anyhow!("the stream was interrupted"))?;
            if n == 0 {
                break;
            }
            shared.write_at(pos, &buf[..n], 0)?;
            pos += n as u64;
        }
    }
    debug!(
        "first {pos} stream bytes of {} arrived in {:?}",
        source.remote_id(),
        started.elapsed()
    );
    let complete = shared.state.lock().have.iter().all(|have| *have);
    if !complete {
        let worker = shared.clone();
        if response.ranged {
            std::thread::Builder::new()
                .name("stream-fetch".into())
                .spawn(move || fetch_loop(worker, source))
                .context("could not start the stream")?;
        } else {
            std::thread::Builder::new()
                .name("stream-fill".into())
                .spawn(move || {
                    let result = pump(&worker, &mut response.reader, 0, pos, None);
                    let complete = worker.state.lock().have.iter().all(|have| *have);
                    if complete {
                        worker.finished();
                    } else {
                        let message = result.err().map_or_else(
                            || "the stream ended early".to_string(),
                            |e| e.to_string(),
                        );
                        worker.fail(message);
                    }
                })
                .context("could not start the stream")?;
        }
    }
    Ok(RemoteReader { shared, pos: 0 })
}

pub fn quality_for(
    setting: &QualitySetting,
    format: Option<&str>,
    bitrate: Option<i32>,
) -> Option<StreamQuality> {
    if setting.is_original() {
        return None;
    }
    let lossless = format.is_some_and(|format| LOSSLESS.contains(&format));
    if !lossless && bitrate.is_some_and(|source| source <= setting.bitrate as i32) {
        return None;
    }
    Some(StreamQuality {
        format: setting.format.clone(),
        bitrate: setting.bitrate,
    })
}

pub fn native_quality(
    setting: &QualitySetting,
    format: Option<&str>,
    bitrate: Option<i32>,
) -> Option<StreamQuality> {
    quality_for(setting, format, bitrate).or_else(|| {
        format
            .filter(|format| UNPLAYABLE_NATIVELY.contains(format))
            .map(|_| StreamQuality {
                format: "mp3".to_string(),
                bitrate: 320,
            })
    })
}

pub fn needs_apple(db: &Database, song_id: &Cuid) -> bool {
    song_id
        .as_str()
        .starts_with(crate::data::catalog::HELD_PREFIX)
        || db.remote_choices(song_id).is_ok_and(|choices| {
            streamable(choices)
                .iter()
                .any(|choice| choice.server.kind == crate::data::models::ServerKind::Apple)
        })
}

pub struct StreamPlan {
    pub format: Option<String>,
    pub bitrate: Option<i32>,
    pub transcoded: bool,
}

fn streamable(mut choices: Vec<RemoteChoice>) -> Vec<RemoteChoice> {
    let apple =
        |choice: &RemoteChoice| choice.server.kind == crate::data::models::ServerKind::Apple;
    if !choices.iter().all(apple) {
        choices.retain(|choice| !apple(choice));
    }
    choices
}

pub fn stream_plan(db: &Database, song_id: &Cuid, setting: &QualitySetting) -> Option<StreamPlan> {
    let choice = streamable(db.remote_choices(song_id).ok()?)
        .into_iter()
        .min_by_key(|choice| std::cmp::Reverse(rank(choice)))?;
    Some(
        match native_quality(setting, choice.format.as_deref(), choice.bitrate) {
            Some(quality) => StreamPlan {
                format: Some(quality.format),
                bitrate: Some(quality.bitrate as i32),
                transcoded: true,
            },
            None => StreamPlan {
                format: choice.format,
                bitrate: choice.bitrate,
                transcoded: false,
            },
        },
    )
}

pub fn audio_info(
    db: &Database,
    song_id: &Cuid,
    setting: &QualitySetting,
    local: Option<&Path>,
    downloaded: Option<&Path>,
) -> AudioInfo {
    if let Some(path) = local {
        let (format, bitrate) = db
            .local_audio_format(&path.to_string_lossy())
            .ok()
            .flatten()
            .unwrap_or_default();
        return AudioInfo {
            format,
            bitrate,
            transcoded: false,
            signal: None,
        };
    }
    if let Some(path) = downloaded {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let (source, bitrate) = db
            .downloaded_audio_format(&name)
            .ok()
            .flatten()
            .unwrap_or_default();
        let stored = path
            .extension()
            .map(|extension| extension.to_string_lossy().into_owned())
            .filter(|extension| !matches!(extension.as_str(), "m4a" | "ogg" | "audio"));
        return AudioInfo {
            format: stored.or(source),
            bitrate,
            transcoded: false,
            signal: None,
        };
    }
    stream_plan(db, song_id, setting)
        .map(|plan| AudioInfo {
            format: plan.format,
            bitrate: plan.bitrate,
            transcoded: plan.transcoded,
            signal: None,
        })
        .unwrap_or_default()
}

impl RemoteReader {
    pub(crate) fn measured_info(&self, duration_ms: i32) -> Option<AudioInfo> {
        let format = self.format()?;
        let bitrate = u64::try_from(duration_ms)
            .ok()
            .and_then(|duration| (self.len() * 8).checked_div(duration))
            .and_then(|kbps| i32::try_from(kbps).ok());
        Some(AudioInfo {
            format: Some(format.to_string()),
            bitrate,
            transcoded: false,
            signal: None,
        })
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ClientKey {
    server_id: Cuid,
    url: String,
    username: String,
    auth: String,
}

#[derive(Clone)]
struct CachedClient {
    client: Client,
}

fn client_cache() -> &'static Mutex<HashMap<ClientKey, CachedClient>> {
    static CACHE: OnceLock<Mutex<HashMap<ClientKey, CachedClient>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn forget_client(server_id: &Cuid) {
    client_cache()
        .lock()
        .retain(|cached, _| &cached.server_id != server_id);
}

pub const APPLE_UNAVAILABLE: &str = "apple music playback is not available yet";

pub const APPLE_PLAYABLE: bool = cfg!(apple_playback);

#[derive(Debug)]
pub struct AppleFailed(pub String);

impl std::fmt::Display for AppleFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AppleFailed {}

fn open_apple(db: &Database, remote_id: &str) -> Result<RemoteReader> {
    #[cfg(apple_playback)]
    {
        crate::data::apple_stream::open(db, remote_id)
            .map_err(|e| anyhow::Error::new(AppleFailed(format!("{e:#}"))))
    }
    #[cfg(not(apple_playback))]
    {
        let _ = (db, remote_id);
        bail!(APPLE_UNAVAILABLE)
    }
}

pub fn client_for(db: &Database, choice: &RemoteChoice) -> Result<Client> {
    if choice.server.kind == crate::data::models::ServerKind::Apple {
        bail!(APPLE_UNAVAILABLE);
    }
    let username = choice.server.username.clone().unwrap_or_default();
    let key = ClientKey {
        server_id: choice.server.id.clone(),
        url: choice.server.url.clone(),
        username: username.clone(),
        auth: choice.server.auth.clone(),
    };
    if let Some(cached) = client_cache().lock().get(&key) {
        return Ok(cached.client.clone());
    }
    let auth = AuthKind::parse(&choice.server.auth).context("unknown login type")?;
    let secret = load_secret(db, &choice.server.id)?;
    let client = Client::new(
        &choice.server.url,
        auth,
        &username,
        &secret,
        ServerInfo::default(),
    )?;
    let mut cache = client_cache().lock();
    cache.retain(|cached, _| cached.server_id != key.server_id);
    cache.insert(
        key,
        CachedClient {
            client: client.clone(),
        },
    );
    Ok(client)
}

fn rank(choice: &RemoteChoice) -> (bool, i32) {
    let lossless = choice
        .format
        .as_deref()
        .is_some_and(|format| LOSSLESS.contains(&format));
    (lossless, choice.bitrate.unwrap_or(0))
}

pub fn open_remote(
    db: &Database,
    song_id: &Cuid,
    setting: &QualitySetting,
) -> Result<RemoteReader> {
    if let Some(adam) = song_id
        .as_str()
        .strip_prefix(crate::data::catalog::HELD_PREFIX)
    {
        return open_apple(db, adam);
    }
    let mut choices = streamable(db.remote_choices(song_id)?);
    if choices.is_empty() {
        bail!("no server has this song");
    }
    choices.sort_by_key(|choice| std::cmp::Reverse(rank(choice)));

    if let Some(choice) = choices
        .iter()
        .find(|choice| choice.server.kind == crate::data::models::ServerKind::Apple)
    {
        return open_apple(db, &choice.remote_id);
    }
    let mut last = anyhow!("no server could be reached");
    for choice in choices {
        for round in 1..=OPEN_ATTEMPTS {
            let attempt = (|| {
                let client = client_for(db, &choice)?;
                let quality = quality_for(setting, choice.format.as_deref(), choice.bitrate);
                start_stream(client, &choice.remote_id, quality)
            })();
            match attempt {
                Ok(reader) => {
                    debug!("streaming {} from {}", song_id, choice.server.name);
                    return Ok(reader);
                }
                Err(e) => {
                    warn!("opening {song_id} on {} failed: {e:#}", choice.server.name);
                    last = e.context(format!("{} failed", choice.server.name));
                    if round < OPEN_ATTEMPTS {
                        std::thread::sleep(Duration::from_millis(300));
                    }
                }
            }
        }
    }
    Err(last)
}

#[cfg(target_os = "ios")]
const UNPLAYABLE_NATIVELY: [&str; 4] = ["vorbis", "wavpack", "ape", "musepack"];
#[cfg(not(target_os = "ios"))]
const UNPLAYABLE_NATIVELY: [&str; 6] = ["opus", "ogg", "oga", "wavpack", "ape", "musepack"];

#[cfg(test)]
pub(crate) mod testing {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    pub fn audio(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 31 % 251) as u8).collect()
    }

    pub fn serve(data: Vec<u8>, ranges: bool) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let data = data.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream);
                    let mut range = None;
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    loop {
                        line.clear();
                        if reader.read_line(&mut line).unwrap_or(0) <= 2 {
                            break;
                        }
                        if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=")
                        {
                            let (a, b) = value.trim().split_once('-').unwrap();
                            range =
                                Some((a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap()));
                        }
                    }
                    let out = reader.get_mut();
                    match range.filter(|_| ranges) {
                        Some((a, b)) => {
                            let b = b.min(data.len() - 1);
                            let _ = write!(
                                out,
                                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{b}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                data.len(),
                                b - a + 1
                            );
                            let _ = out.write_all(&data[a..=b]);
                        }
                        None => {
                            let _ = write!(
                                out,
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                data.len()
                            );
                            let _ = out.write_all(&data);
                        }
                    }
                });
            }
        });
        url
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{audio, serve};
    use super::*;
    fn client(url: &str) -> Client {
        Client::new(url, AuthKind::Token, "me", "pw", ServerInfo::default()).unwrap()
    }

    #[test]
    fn lossless_shows_bits_and_rate_while_lossy_shows_the_bitrate() {
        let info = |format: &str, sample_rate, bit_depth| {
            AudioInfo {
                format: Some(format.to_string()),
                bitrate: Some(320),
                transcoded: false,
                signal: Some(Signal {
                    sample_rate,
                    bit_depth,
                }),
            }
            .quality()
        };
        assert_eq!(
            info("flac", 96_000, Some(24)).as_deref(),
            Some("24-bit / 96 kHz")
        );
        assert_eq!(
            info("alac", 44_100, Some(16)).as_deref(),
            Some("16-bit / 44.1 kHz")
        );
        assert_eq!(info("flac", 48_000, None).as_deref(), Some("48 kHz"));
        assert_eq!(info("mp3", 44_100, None).as_deref(), Some("320 kbps"));
        assert_eq!(AudioInfo::default().quality(), None);
    }

    #[test]
    #[ignore = "needs a signed-in FairPlay session"]
    fn live_apple_streaming() {
        use crate::data::config::QualitySetting;
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .try_init();
        let dir = std::env::temp_dir().join(format!("vleer_apple_stream_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let session = dirs::data_dir().unwrap().join("am-dl/session");
        if session.exists() {
            copy_tree(&session, &dir.join("fairplay/session")).unwrap();
        }
        crate::paths::set_data_dir(dir.clone());
        let db = Database::new(&dir.join("library.db")).unwrap();

        db.add_apple_server(&Cuid::new(), "Apple Music", None)
            .unwrap();
        let quality = QualitySetting {
            format: "original".into(),
            bitrate: 128,
        };
        let song = Cuid::from("catalog:1884145093".to_string());
        let mut reader = open_remote(&db, &song, &quality).expect("apple stream");
        let mut total = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let read = reader.read(&mut buf).expect("stream read");
            if read == 0 {
                break;
            }
            total += read as u64;
        }
        eprintln!("apple stream delivered {total} bytes");
        assert!(total > 1_000_000, "only {total} bytes arrived");
        assert!(!reader.failed(), "the stream failed halfway");

        reader.seek(SeekFrom::Start(total / 2)).expect("seek");
        let read = reader.read(&mut buf).expect("read after seek");
        assert!(read > 0, "nothing left to read after seeking");
    }

    fn copy_tree(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let target = to.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                copy_tree(&entry.path(), &target)?;
            } else {
                std::fs::copy(entry.path(), target)?;
            }
        }
        Ok(())
    }

    #[test]
    #[ignore]
    fn live_streaming_from_real_servers() {
        use crate::data::config::QualitySetting;
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .try_init();
        let source = dirs::data_dir().unwrap().join("vleer");
        let dir = std::env::temp_dir().join(format!("vleer_live_stream_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["library.db", "library.db-wal", "library.db-shm"] {
            let path = source.join(name);
            if path.exists() {
                std::fs::copy(path, dir.join(name)).unwrap();
            }
        }
        let db = Database::new(&dir.join("library.db")).unwrap();
        let quality = QualitySetting {
            format: "original".into(),
            bitrate: 128,
        };
        for server in db.get_servers().unwrap() {
            if !server.url.contains("pandadev.net") {
                continue;
            }
            let links = db.favorite_links(&server.id).unwrap();
            let mut tested = 0;
            for (_, _, song_id, _, _) in links {
                if tested >= 4 {
                    break;
                }
                let Some(song) = db.get_song(&song_id).ok().flatten() else {
                    continue;
                };
                if song.file_path.is_some() {
                    continue;
                }
                if db.downloaded_file(&song_id).ok().flatten().is_some() {
                    continue;
                }
                tested += 1;
                eprintln!(
                    "--- {} / {} ({}, {:?})",
                    server.name, song.title, song.id, song.file_path
                );
                let started = Instant::now();
                let mut reader = match open_remote(&db, &song_id, &quality) {
                    Ok(reader) => {
                        eprintln!("  open_remote ok in {:?}", started.elapsed());
                        reader
                    }
                    Err(e) => {
                        eprintln!("  OPEN_REMOTE FAILED: {e:#}");
                        continue;
                    }
                };
                let mut head = [0u8; 16];
                match reader.read_exact(&mut head) {
                    Ok(()) => eprintln!(
                        "  first 16 bytes {:02x?} ({}) in {:?}",
                        &head[..4],
                        String::from_utf8_lossy(&head[..4]),
                        started.elapsed()
                    ),
                    Err(e) => {
                        eprintln!("  FIRST READ FAILED: {e}");
                        continue;
                    }
                }
                let mut buf = vec![0u8; 256 * 1024];
                let read_start = Instant::now();
                let mut total = 0usize;
                while total < 1024 * 1024 {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => total += n,
                        Err(e) => {
                            eprintln!("  MID-READ FAILED after {total}: {e}");
                            break;
                        }
                    }
                }
                eprintln!("  read {total} bytes in {:?}", read_start.elapsed());
                drop(reader);
                let decode_start = Instant::now();
                match open_remote(&db, &song_id, &quality)
                    .map_err(|e| e.context("stream"))
                    .and_then(|reader| {
                        crate::data::metadata::open_remote_decoder(reader)
                            .map(|_| ())
                            .map_err(|e| e.context("decoder"))
                    }) {
                    Ok(()) => eprintln!("  decoder probe ok in {:?}", decode_start.elapsed()),
                    Err(e) => eprintln!("  DECODER FAILED: {e:#}"),
                }
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_ranged_stream_reads_back_exactly_and_seeks_to_unfetched_parts() {
        let data = audio(2_300_000);
        let mut reader = start_stream(client(&serve(data.clone(), true)), "id", None).unwrap();
        assert_eq!(reader.len(), data.len() as u64);

        reader.seek(SeekFrom::End(-1000)).unwrap();
        let mut tail = vec![0u8; 1000];
        reader.read_exact(&mut tail).unwrap();
        assert_eq!(tail, &data[data.len() - 1000..]);

        reader.seek(SeekFrom::Start(1_234_567)).unwrap();
        let mut middle = vec![0u8; 5000];
        reader.read_exact(&mut middle).unwrap();
        assert_eq!(middle, &data[1_234_567..1_239_567]);

        reader.seek(SeekFrom::Start(0)).unwrap();
        let mut everything = Vec::new();
        reader.read_to_end(&mut everything).unwrap();
        assert_eq!(everything, data);
    }

    #[test]
    fn the_completion_hook_runs_once_with_the_whole_file() {
        let data = audio(1_400_000);
        let reader = start_stream(client(&serve(data.clone(), true)), "id", None).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();

        reader.handle().on_complete(move |path| {
            tx.send(std::fs::read(path).unwrap()).unwrap();
        });

        let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(got, data);
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    }

    #[test]
    fn a_server_without_range_support_still_plays_from_a_full_download() {
        let data = audio(900_000);
        let mut reader = start_stream(client(&serve(data.clone(), false)), "id", None).unwrap();
        reader.seek(SeekFrom::Start(700_000)).unwrap();
        let mut chunk = vec![0u8; 100];
        reader.read_exact(&mut chunk).unwrap();
        assert_eq!(chunk, &data[700_000..700_100]);
    }

    #[test]
    fn the_cache_file_goes_away_with_the_reader() {
        let data = audio(600_000);
        let reader = start_stream(client(&serve(data, true)), "id", None).unwrap();
        let path = reader.shared.path.clone();
        assert!(path.exists());
        drop(reader);
        std::thread::sleep(Duration::from_millis(300));
        assert!(!path.exists());
    }

    #[test]
    fn transcoding_only_happens_when_it_would_actually_shrink_the_file() {
        let setting = |format: &str, bitrate| QualitySetting {
            format: format.into(),
            bitrate,
        };
        assert_eq!(
            quality_for(&setting("original", 128), Some("flac"), Some(900)),
            None
        );
        assert_eq!(
            quality_for(&setting("opus", 128), Some("flac"), Some(900)),
            Some(StreamQuality {
                format: "opus".into(),
                bitrate: 128
            })
        );
        assert_eq!(
            quality_for(&setting("opus", 192), Some("mp3"), Some(128)),
            None
        );
        assert_eq!(
            quality_for(&setting("opus", 192), Some("mp3"), Some(192)),
            None
        );
        assert!(quality_for(&setting("aac", 96), Some("mp3"), Some(320)).is_some());
        assert!(quality_for(&setting("mp3", 128), Some("mp3"), None).is_some());
        assert_eq!(
            quality_for(&setting("weird", 128), Some("flac"), None),
            None
        );
    }

    #[test]
    fn lossless_copies_are_tried_before_lossy_ones() {
        let choice = |format: &str, bitrate| RemoteChoice {
            server: crate::data::models::Server {
                id: Cuid::new(),
                name: String::new(),
                url: String::new(),
                username: None,
                auth: "token".into(),
                priority: 0,
                sync_marker: None,
                last_synced: None,
                song_count: 0,
                scrobbles: false,
                kind: crate::data::models::ServerKind::Subsonic,
            },
            remote_id: String::new(),
            format: Some(format.into()),
            bitrate: Some(bitrate),
        };
        assert!(rank(&choice("flac", 900)) > rank(&choice("mp3", 320)));
        assert!(rank(&choice("mp3", 320)) > rank(&choice("mp3", 128)));
    }
}
