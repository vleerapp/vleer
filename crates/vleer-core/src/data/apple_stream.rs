use crate::data::db::Database;
use crate::data::models::{Cuid, ServerKind};
use crate::data::streaming::{BLOCK, Origin, RemoteReader, Shared, State};
use crate::data::subsonic::{StreamResponse, parse_content_range};
use crate::data::sync::{load_secret, playback_secret_id};
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::{Condvar, Mutex};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tracing::{debug, warn};
use vleer_fairplay::{Engine, Key, Prompt};

const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
const RETRIES: u32 = 5;

pub fn open(db: &Database, remote_id: &str) -> Result<RemoteReader> {
    let Some(adam) = adam_id(db, remote_id)? else {
        let url = apple_session(db)?.uploaded_asset(remote_id)?;
        debug!("apple sent the uploaded file for {remote_id}");
        return crate::data::streaming::start_upload_stream(remote_id, url);
    };
    let (engine, plan) = lease(db, adam)?;

    let init_raw = get_range(
        &plan.init_url,
        plan.init_start,
        plan.init_start + plan.init_len - 1,
    )?;

    let init = match vleer_fairplay::clear_init(&init_raw) {
        Ok(clear) => clear,
        Err(error) => {
            debug!("using the init segment as it arrived: {error}");
            init_raw
        }
    };
    if init.is_empty() {
        bail!("apple sent an empty init segment");
    }

    let format = if init.windows(4).any(|tag| tag == b"alac") {
        "alac"
    } else {
        "aac"
    };
    let init_len = init.len() as u64;
    let total = init_len + plan.segments.iter().map(|(_, _, len, _)| *len).sum::<u64>();
    let path = crate::data::streaming::cache_dir()?.join(format!("{}.part", Cuid::new()));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.set_len(total)?;

    let blocks = total.div_ceil(BLOCK) as usize;
    let mut segments = Vec::with_capacity(plan.segments.len());
    let mut at = init_len;
    for (url, start, len, key) in plan.segments {
        segments.push(Segment {
            url,
            start,
            len,
            at,
            key,
        });
        at += len;
    }

    let mut covering = vec![0usize; blocks];
    for segment in &segments {
        let from = (segment.at / BLOCK) as usize;
        let to = ((segment.at + segment.len - 1) / BLOCK) as usize;
        for count in &mut covering[from..=to] {
            *count += 1;
        }
    }
    let remaining: Vec<AtomicUsize> = covering.into_iter().map(AtomicUsize::new).collect();

    let source = Arc::new(AppleSource {
        engine,
        adam,
        segments,
        keys: Mutex::new(HashMap::new()),
    });
    let shared = Arc::new(Shared {
        origin: Some(Origin::Apple(source.clone())),
        path,
        file: Mutex::new(file),
        len: total,
        format: Some(format),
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
    shared.write_at(0, &init, 0)?;

    let worker = shared.clone();
    std::thread::Builder::new()
        .name("apple-stream".into())
        .spawn(move || fetch_loop(worker, source, remaining))
        .context("could not start the stream")?;
    Ok(RemoteReader::from_shared(shared))
}

fn lease(db: &Database, adam: u64) -> Result<(Arc<Engine>, Plan)> {
    let engine = engine(db)?;
    let playlist = engine
        .playlist(adam)
        .map_err(|e| anyhow!("apple would not lease a stream for this song: {e}"))?;
    debug!("apple leased a stream for {adam}: {playlist}");

    let media_url = media_playlist(&playlist)?;
    let media = get_text(&media_url)?;
    let base = format!("{}/", dir_of(&media_url)?);
    let plan = parse_media(&media, &base)?;
    Ok((engine, plan))
}

fn key_for(engine: &Engine, keys: &mut HashMap<String, Key>, adam: u64, uri: &str) -> Result<Key> {
    if let Some(key) = keys.get(uri) {
        return Ok(*key);
    }
    let adam = if uri.contains("P000000000") {
        "0".to_string()
    } else {
        adam.to_string()
    };
    debug!("requesting the apple key for {adam}: {uri}");
    let key = engine
        .key(&adam, uri)
        .map_err(|e| anyhow!("apple would not hand out a key: {e}"))?;
    debug!("apple key for {adam} arrived");
    keys.insert(uri.to_string(), key);
    Ok(key)
}

#[cfg(apple_playback)]
pub fn download(
    db: &Database,
    remote_id: &str,
    destination: &Path,
    progress: &dyn Fn(u64, u64) -> bool,
) -> Result<&'static str> {
    let Some(adam) = adam_id(db, remote_id)? else {
        bail!("this song is not on Apple Music");
    };
    let (engine, plan) = lease(db, adam)?;
    let init_raw = get_range(
        &plan.init_url,
        plan.init_start,
        plan.init_start + plan.init_len - 1,
    )?;
    let init = vleer_fairplay::clear_init(&init_raw)
        .map_err(|e| anyhow!("apple's song could not be prepared: {e}"))?;
    let format = if init.windows(4).any(|tag| tag == b"alac") {
        "alac"
    } else {
        "aac"
    };
    let total: u64 = plan.segments.iter().map(|(_, _, len, _)| *len).sum();
    let mut done = 0u64;
    let mut keys = HashMap::new();
    let mut segments = Vec::with_capacity(plan.segments.len());
    for (url, start, len, key_uri) in &plan.segments {
        let mut raw = get_range(url, *start, start + len - 1)?;
        if let Some(uri) = key_uri {
            let key = key_for(&engine, &mut keys, adam, uri)?;
            engine
                .decrypt_segment(&key, &mut raw)
                .map_err(|e| anyhow!("apple could not decrypt a segment: {e}"))?;
        }
        let rebuilt = vleer_fairplay::rebuild_segment(&raw)
            .map_err(|e| anyhow!("apple sent an unusable audio segment: {e}"))?;
        segments.push(rebuilt);
        done += len;
        if !progress(done, total) {
            bail!("the download was cancelled");
        }
    }
    let file = vleer_fairplay::defragment(&init, &segments)
        .map_err(|e| anyhow!("apple's audio could not be assembled: {e}"))?;
    if file.is_empty() {
        bail!("apple sent no audio");
    }
    if !progress(total, total) {
        bail!("the download was cancelled");
    }
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    std::io::Write::write_all(&mut out, &file)?;
    Ok(format)
}

pub(crate) struct AppleSource {
    engine: Arc<Engine>,
    adam: u64,
    segments: Vec<Segment>,
    keys: Mutex<HashMap<String, Key>>,
}

impl AppleSource {
    pub(crate) fn prefetch(&self, shared: &Shared, first: usize, last: usize) {
        let found = {
            let mut state = shared.state.lock();
            if state.closed {
                return;
            }
            let missing = (first..=last)
                .chain(0..first)
                .find(|block| state.have.get(*block).is_some_and(|have| !*have));
            if let Some(block) = missing {
                state.wanted = block;
            }
            missing
        };
        if found.is_some() {
            shared.cv.notify_all();
        }
    }

    fn key(&self, uri: &str) -> Result<Key> {
        key_for(&self.engine, &mut self.keys.lock(), self.adam, uri)
    }
}

struct Segment {
    url: String,

    start: u64,
    len: u64,

    at: u64,
    key: Option<String>,
}

fn fetch_loop(shared: Arc<Shared>, source: Arc<AppleSource>, remaining: Vec<AtomicUsize>) {
    let mut done = vec![false; source.segments.len()];
    let mut failures = 0u32;
    loop {
        if shared.state.lock().closed {
            return;
        }
        if done.iter().all(|done| *done) {
            shared.finished();
            return;
        }
        let wanted = shared.state.lock().wanted as u64;
        let index = choose(&source.segments, &done, wanted);
        let segment = &source.segments[index];
        match fetch_segment(&source, segment) {
            Ok(raw) => {
                if let Err(error) = shared.write_raw(segment.at, &raw) {
                    shared.fail(error.to_string());
                    return;
                }
                let from = (segment.at / BLOCK) as usize;
                let to = ((segment.at + segment.len - 1) / BLOCK) as usize;
                for (block, left) in remaining.iter().enumerate().take(to + 1).skip(from) {
                    if left.fetch_sub(1, Ordering::SeqCst) == 1 {
                        shared.mark_ready(block);
                    }
                }
                done[index] = true;
                failures = 0;
            }
            Err(error) => {
                failures += 1;
                if failures >= RETRIES {
                    warn!("apple stream failed: {error:#}");
                    shared.fail(format!("{error:#}"));
                    return;
                }
                debug!("segment {index} failed ({failures}/{RETRIES}): {error:#}");
                std::thread::sleep(Duration::from_millis(400 * failures as u64));
            }
        }
    }
}

fn choose(segments: &[Segment], done: &[bool], wanted: u64) -> usize {
    segments
        .iter()
        .enumerate()
        .find(|(index, segment)| {
            !done[*index] && wanted >= segment.at && wanted < segment.at + segment.len
        })
        .map(|(index, _)| index)
        .or_else(|| done.iter().position(|done| !*done))
        .expect("a missing segment")
}

fn fetch_segment(source: &AppleSource, segment: &Segment) -> Result<Vec<u8>> {
    let mut raw = get_range(&segment.url, segment.start, segment.start + segment.len - 1)?;
    if let Some(uri) = &segment.key {
        let key = source.key(uri)?;
        source
            .engine
            .decrypt_segment(&key, &mut raw)
            .map_err(|e| anyhow!("apple could not decrypt a segment: {e}"))?;
    }
    Ok(raw)
}

fn adam_id(db: &Database, remote_id: &str) -> Result<Option<u64>> {
    if let Ok(adam) = remote_id.parse::<u64>() {
        return Ok(Some(adam));
    }
    static CATALOG_IDS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    let cache = CATALOG_IDS.get_or_init(Default::default);
    if let Some(adam) = cache.lock().get(remote_id) {
        return Ok(Some(*adam));
    }
    let Some(catalog_id) = apple_session(db)?.library_catalog_id(remote_id)? else {
        return Ok(None);
    };
    let adam: u64 = catalog_id
        .parse()
        .map_err(|_| anyhow!("apple sent an unusable catalog id"))?;
    cache.lock().insert(remote_id.to_string(), adam);
    debug!("apple library id {remote_id} is catalog song {adam}");
    Ok(Some(adam))
}

fn apple_server(db: &Database) -> Result<crate::data::models::Server> {
    db.get_servers()?
        .into_iter()
        .find(|server| server.kind == ServerKind::Apple)
        .context("no Apple Music source is set up")
}

static SESSION: Mutex<Option<(Cuid, Arc<vleer_apple::Session>)>> = Mutex::new(None);

fn apple_session(db: &Database) -> Result<Arc<vleer_apple::Session>> {
    let server = apple_server(db)?;
    if let Some((id, session)) = SESSION.lock().as_ref()
        && *id == server.id
    {
        return Ok(session.clone());
    }
    let token = load_secret(db, &server.id)?;
    let session = Arc::new(vleer_apple::Session::new(&token)?);
    *SESSION.lock() = Some((server.id.clone(), session.clone()));
    Ok(session)
}

const ACCOUNT: &str = "account";

static ENGINE: Mutex<Option<Arc<Engine>>> = Mutex::new(None);

static REFUSED: Mutex<Option<String>> = Mutex::new(None);

fn account_file(db: &Database) -> PathBuf {
    db.data_dir().join("fairplay").join(ACCOUNT)
}

pub fn sign_in(db: &Database, user: &str, password: &str) -> Result<String> {
    let engine = started_engine(&mut ENGINE.lock(), db)?;
    let _ = std::fs::remove_file(account_file(db));
    let tokens = engine
        .sign_in(user, password)
        .map_err(|e| anyhow!("apple sign-in failed: {e}"))?;
    *REFUSED.lock() = None;
    *SESSION.lock() = None;
    note_account(db, user);
    Ok(tokens.music_token)
}

fn note_account(db: &Database, user: &str) {
    if let Err(e) = std::fs::write(account_file(db), user) {
        warn!("could not note which account is signed in: {e}");
    }
}

pub fn sign_out(db: &Database) {
    *REFUSED.lock() = None;
    *SESSION.lock() = None;
    let _ = std::fs::remove_file(account_file(db));
    match ENGINE.lock().as_ref() {
        Some(engine) => {
            if let Err(e) = engine.sign_out() {
                warn!("could not sign out of apple music playback: {e}");
            }
        }
        None => {
            let _ = std::fs::remove_dir_all(db.data_dir().join("fairplay").join("session"));
        }
    }
}

fn engine(db: &Database) -> Result<Arc<Engine>> {
    let mut slot = ENGINE.lock();
    let engine = started_engine(&mut slot, db)?;
    ensure_signed_in(db, &engine)?;
    Ok(engine)
}

fn started_engine(slot: &mut Option<Arc<Engine>>, db: &Database) -> Result<Arc<Engine>> {
    if let Some(engine) = slot.as_ref() {
        return Ok(engine.clone());
    }
    let dir = vleer_fairplay::prepare(db.data_dir()).map_err(|e| anyhow!("{e}"))?;
    let engine = Arc::new(vleer_fairplay::open(&dir, Arc::new(FairPlayPrompt))?);
    *slot = Some(engine.clone());
    Ok(engine)
}

fn ensure_signed_in(db: &Database, engine: &Engine) -> Result<()> {
    let server = apple_server(db)?;
    let user = server
        .username
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let account = account_file(db);

    let current = user.is_none_or(|user| {
        std::fs::read_to_string(&account).is_ok_and(|signed_in| signed_in == user)
    });
    if current && engine.signed_in() {
        return Ok(());
    }

    let user = user.context("sign in to Apple Music with your email in Settings to play it")?;
    if let Some(reason) = REFUSED.lock().clone() {
        bail!(reason);
    }
    let password = load_secret(db, &playback_secret_id(&server.id))
        .context("sign in to Apple Music with your email in Settings to play it")?;
    match engine.sign_in(user, &password) {
        Ok(tokens) => {
            debug!(
                "apple playback signed in for storefront {}",
                tokens.storefront
            );
            note_account(db, user);
            Ok(())
        }
        Err(error) => {
            let reason = format!(
                "apple sign-in failed: {error}. Sign in to Apple Music again in Settings to retry"
            );
            *REFUSED.lock() = Some(reason.clone());
            bail!(reason)
        }
    }
}

struct FairPlayPrompt;

impl Prompt for FairPlayPrompt {
    fn verification_code(&self, title: &str, message: &str) -> Option<String> {
        match crate::prompt::ask(crate::prompt::Ask::Code {
            title: title.to_string(),
            message: message.to_string(),
        }) {
            Some(crate::prompt::Answer::Text(code)) => Some(code),
            _ => None,
        }
    }

    fn dialog(&self, title: &str, message: &str, buttons: &[String]) -> Option<usize> {
        crate::media::playback::clear_failure();
        match crate::prompt::ask(crate::prompt::Ask::Dialog {
            title: title.to_string(),
            message: message.to_string(),
            buttons: buttons.to_vec(),
        }) {
            Some(crate::prompt::Answer::Choice(index)) => Some(index),
            _ => None,
        }
    }
}

struct Plan {
    init_url: String,
    init_start: u64,
    init_len: u64,

    segments: Vec<(String, u64, u64, Option<String>)>,
}

fn media_playlist(master: &str) -> Result<String> {
    let text = get_text(master)?;
    if !text.contains("#EXT-X-STREAM-INF") {
        return Ok(master.to_string());
    }
    let base = format!("{}/", dir_of(master)?);
    let mut chosen: Option<(bool, String)> = None;
    let mut lossless = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("#EXT-X-STREAM-INF:") {
            lossless = line.to_ascii_lowercase().contains("alac");
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let better = chosen.as_ref().is_none_or(|(have, _)| !*have && lossless);
        if better {
            chosen = Some((lossless, resolve(&base, line)));
        }
        if chosen.as_ref().is_some_and(|(have, _)| *have) {
            break;
        }
    }
    let (_, url) = chosen.context("apple's playlist lists no variants")?;
    Ok(url)
}

fn parse_media(media: &str, base: &str) -> Result<Plan> {
    let mut init_url = String::new();
    let mut init_start = 0u64;
    let mut init_len = 0u64;
    let mut segments = Vec::new();
    let mut key: Option<String> = None;
    let mut pending: Option<(u64, u64)> = None;
    for line in media.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            init_url = resolve(base, &attribute(rest, "URI").context("init without a uri")?);
            if let Some(range) = attribute(rest, "BYTERANGE") {
                let (len, start) = split_range(&range)?;
                init_len = len;
                init_start = start;
            }
        } else if let Some(rest) = line.strip_prefix("#EXT-X-KEY:") {
            key = if rest.contains("METHOD=NONE") {
                None
            } else {
                attribute(rest, "URI")
            };
        } else if let Some(rest) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            let (len, start) = split_range(rest.trim())?;
            pending = Some((start, len));
        } else if !line.is_empty() && !line.starts_with('#') {
            let url = resolve(base, line);
            let (start, len) = match pending.take() {
                Some(range) => range,
                None => (0, content_len(&url)?),
            };
            segments.push((url, start, len, key.clone()));
        }
    }
    if init_url.is_empty() {
        bail!("apple's playlist has no init segment");
    }
    if init_len == 0 {
        init_len = content_len(&init_url)?;
    }
    if segments.is_empty() {
        bail!("apple's playlist has no segments");
    }
    Ok(Plan {
        init_url,
        init_start,
        init_len,
        segments,
    })
}

fn split_range(range: &str) -> Result<(u64, u64)> {
    let (len, start) = range
        .split_once('@')
        .context("a byte range without an offset")?;
    Ok((
        len.parse().context("a byte range length")?,
        start.parse().context("a byte range offset")?,
    ))
}

fn attribute(line: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = line.find(&needle)? + needle.len();
    let end = line[start..].find('"')?;
    Some(line[start..start + end].to_string())
}

fn dir_of(url: &str) -> Result<&str> {
    let cut = url.rfind('/').context("a playlist url without a slash")?;
    Ok(&url[..cut])
}

fn resolve(base: &str, relative: &str) -> String {
    if relative.starts_with("http") {
        relative.to_string()
    } else if let Some(rest) = relative.strip_prefix('/') {
        let origin_end = base[8..].find('/').map(|i| i + 8).unwrap_or(base.len());
        format!("{}{}", &base[..origin_end], rest)
    } else {
        format!("{base}{relative}")
    }
}

pub(crate) fn open_upload(url: &str, start: u64, end: u64) -> Result<StreamResponse> {
    let response = ureq::get(url)
        .config()
        .timeout_global(Some(HTTP_TIMEOUT))
        .build()
        .header("Range", &format!("bytes={start}-{end}"))
        .call()
        .map_err(apple_refused)?;
    let header = |name| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
    };
    let ranged = response.status().as_u16() == 206;
    let (start, total) = if ranged {
        header("content-range")
            .and_then(parse_content_range)
            .context("apple did not say which part of the song it sent")?
    } else {
        let total = header("content-length").and_then(|value| value.parse().ok());
        (0, total.context("apple did not say how long the song is")?)
    };
    let content_type = header("content-type").unwrap_or_default().to_string();
    Ok(StreamResponse {
        start,
        total,
        ranged,
        content_type,
        reader: Box::new(response.into_body().into_reader()),
    })
}

fn get_text(url: &str) -> Result<String> {
    let response = ureq::get(url)
        .config()
        .timeout_global(Some(HTTP_TIMEOUT))
        .build()
        .call()
        .map_err(|e| anyhow!("apple's playlist could not be fetched: {e}"))?;
    let mut raw = Vec::new();
    response.into_body().into_reader().read_to_end(&mut raw)?;
    String::from_utf8(raw).map_err(|_| anyhow!("apple's playlist is not text"))
}

fn get_range(url: &str, start: u64, end: u64) -> Result<Vec<u8>> {
    let response = ureq::get(url)
        .config()
        .timeout_global(Some(HTTP_TIMEOUT))
        .build()
        .header("Range", &format!("bytes={start}-{end}"))
        .call()
        .map_err(apple_refused)?;
    let mut data = Vec::new();
    response.into_body().into_reader().read_to_end(&mut data)?;
    if data.is_empty() {
        bail!("apple sent an empty piece of audio");
    }
    Ok(data)
}

fn apple_refused(error: ureq::Error) -> anyhow::Error {
    anyhow!("apple refused a piece of audio: {error}")
}

fn content_len(url: &str) -> Result<u64> {
    let response = ureq::get(url)
        .config()
        .timeout_global(Some(HTTP_TIMEOUT))
        .build()
        .header("Range", "bytes=0-0")
        .call()
        .map_err(apple_refused)?;
    if let Some(total) = response
        .headers()
        .get("content-range")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.rsplit_once('/'))
        .and_then(|(_, total)| total.trim().parse().ok())
    {
        return Ok(total);
    }
    response
        .headers()
        .get("content-length")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok())
        .context("apple did not say how long a piece is")
}
