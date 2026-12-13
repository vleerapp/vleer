use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use parking_lot::Mutex;

use crate::data::config::{Config, QualitySetting};
use crate::data::db::Database;
use crate::data::models::Cuid;
use crate::data::streaming;
use crate::data::subsonic::looks_like_error_body;
use rodio::Source;

const KEPT_TRANSCODES: usize = 4;

type Slot = Arc<Mutex<Option<PathBuf>>>;
type SourceSlot = Arc<Mutex<Option<streaming::RemoteReader>>>;

const KEPT_SOURCES: usize = 3;
static SOURCES: LazyLock<Mutex<VecDeque<(String, SourceSlot)>>> = LazyLock::new(Mutex::default);

fn shared_source(
    db: &Database,
    id: &str,
    setting: &QualitySetting,
) -> anyhow::Result<streaming::RemoteReader> {
    let key = format!("{id}-{}-{}", setting.format, setting.bitrate);
    let slot = {
        let mut kept = SOURCES.lock();
        match kept.iter().find(|(held, _)| held == &key) {
            Some((_, slot)) => slot.clone(),
            None => {
                let slot = SourceSlot::default();
                kept.push_back((key, slot.clone()));
                while kept.len() > KEPT_SOURCES {
                    kept.pop_front();
                }
                slot
            }
        }
    };
    let mut held = slot.lock();
    if let Some(reader) = held.as_ref().filter(|reader| !reader.failed()) {
        return Ok(reader.fork());
    }
    let reader = streaming::open_remote(db, &Cuid::from(id.to_string()), setting)?;
    let fork = reader.fork();
    *held = Some(reader);
    Ok(fork)
}

static TRANSCODES: LazyLock<Mutex<VecDeque<(String, Slot)>>> = LazyLock::new(Mutex::default);

pub struct StreamProxy {
    port: u16,
}

impl StreamProxy {
    pub fn start(db: Database, config: Config) -> Option<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
        let port = listener.local_addr().ok()?.port();
        std::thread::Builder::new()
            .name("stream-proxy".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let (db, config) = (db.clone(), config.clone());
                    std::thread::spawn(move || {
                        if let Err(error) = serve(stream, &db, &config) {
                            tracing::warn!("proxy serve ended with error: {error}");
                        }
                    });
                }
            })
            .ok()?;
        Some(Self { port })
    }

    pub fn url_for(&self, song_id: &str) -> String {
        format!("http://127.0.0.1:{}/stream/{song_id}", self.port)
    }
}

fn parse_range(value: &str) -> Option<(u64, u64)> {
    let spec = value.trim().strip_prefix("bytes=")?;
    let (start, end) = spec.split_once('-')?;
    let start = start.trim().parse::<u64>().ok()?;
    let end = match end.trim() {
        "" => u64::MAX,
        end => end.parse::<u64>().ok()?,
    };
    Some((start, end))
}

fn song_id(path: &str) -> Option<String> {
    let name = path.strip_prefix("/stream/")?;
    let id: String = name
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    (!id.is_empty()).then_some(id)
}

fn reply(out: &mut TcpStream, status: &str) -> std::io::Result<()> {
    write!(
        out,
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

fn serve(stream: TcpStream, db: &Database, config: &Config) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut range = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? <= 2 {
            break;
        }
        let lower = header.to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("range:") {
            range = parse_range(value);
        }
    }
    let mut out = stream;
    out.set_read_timeout(None)?;
    let Some(id) = song_id(&path) else {
        return reply(&mut out, "404 Not Found");
    };
    if method != "GET" && method != "HEAD" {
        return reply(&mut out, "405 Method Not Allowed");
    }
    let head = method == "HEAD";
    tracing::debug!("proxy {method} {path} range={range:?}");
    let setting = config.get().servers.stream.clone();
    if streaming::proxy_decodes(db, &Cuid::from(id.clone()), &setting) {
        match serve_pcm(&mut out, db, &id, &setting, range, head) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => {
                tracing::warn!("proxy pcm failed: {error}");
                return Err(error);
            }
        }
    }
    if streaming::proxy_transcodes(db, &Cuid::from(id.clone()), &setting) {
        return serve_transcode(&mut out, db, &id, &setting, range, head);
    }
    let ask = if head { Some((0, 0)) } else { range };
    let response = match streaming::open_proxy_stream(db, &Cuid::from(id), &setting, ask) {
        Ok(response) => response,
        Err(error) => {
            tracing::warn!("proxy upstream open failed: {error:#}");
            return reply(&mut out, "502 Bad Gateway");
        }
    };
    tracing::debug!(
        "proxy upstream ok total={} ranged={} start={} type={}",
        response.total,
        response.ranged,
        response.start,
        response.content_type
    );
    let content_type = match response.content_type.as_str() {
        "" => "audio/mpeg".to_string(),
        "audio/opus" => "audio/ogg".to_string(),
        other => other.to_string(),
    };
    let total = response.total;
    let mut body = response.reader;

    if head {
        write!(
            out,
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
        )?;
        return Ok(());
    }

    let Some((from, to)) = range.filter(|_| total > 0) else {
        let length = if total > 0 {
            format!("Content-Length: {total}\r\n")
        } else {
            String::new()
        };
        write!(
            out,
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\n{length}Connection: close\r\n\r\n"
        )?;
        return pump(&mut body, &mut out, u64::MAX);
    };

    if !response.ranged {
        std::io::copy(&mut body.by_ref().take(from), &mut std::io::sink())?;
    }
    let start = if response.ranged {
        response.start
    } else {
        from
    };
    let end = to.min(total.saturating_sub(1));
    if start > end {
        return reply(&mut out, "416 Range Not Satisfiable");
    }
    let length = end - start + 1;
    write!(
        out,
        "HTTP/1.1 206 Partial Content\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
    )?;
    pump(&mut body, &mut out, length)
}

fn slot(key: &str) -> Slot {
    let mut kept = TRANSCODES.lock();
    if let Some((_, slot)) = kept.iter().find(|(held, _)| held == key) {
        return slot.clone();
    }
    let slot = Slot::default();
    kept.push_back((key.to_string(), slot.clone()));
    while kept.len() > KEPT_TRANSCODES {
        if let Some((_, old)) = kept.pop_front()
            && let Some(path) = old.try_lock().and_then(|path| path.clone())
        {
            let _ = std::fs::remove_file(path);
        }
    }
    slot
}

fn fetch_transcode(
    db: &Database,
    id: &str,
    setting: &QualitySetting,
    key: &str,
) -> anyhow::Result<PathBuf> {
    let mut response =
        streaming::open_proxy_stream(db, &Cuid::from(id.to_string()), setting, None)?;
    let path = streaming::cache_dir()?.join(format!("{key}.part"));
    let written = std::io::copy(&mut response.reader, &mut File::create(&path)?)?;
    let mut first = [0u8; 1];
    let first = (File::open(&path)?.read(&mut first)? == 1).then_some(first[0]);
    if written == 0 || looks_like_error_body(written, first) {
        let _ = std::fs::remove_file(&path);
        anyhow::bail!("the server sent no audio");
    }
    Ok(path)
}

fn serve_transcode(
    out: &mut TcpStream,
    db: &Database,
    id: &str,
    setting: &QualitySetting,
    range: Option<(u64, u64)>,
    head: bool,
) -> std::io::Result<()> {
    let key = format!("{id}-{}-{}", setting.format, setting.bitrate);
    let slot = slot(&key);
    let path = {
        let mut held = slot.lock();
        match held.clone().filter(|path| path.exists()) {
            Some(path) => path,
            None => match fetch_transcode(db, id, setting, &key) {
                Ok(path) => held.insert(path).clone(),
                Err(error) => {
                    tracing::warn!("proxy transcode failed: {error:#}");
                    return reply(out, "502 Bad Gateway");
                }
            },
        }
    };
    let mut file = File::open(&path)?;
    let total = file.metadata()?.len();
    let content_type = match path_format(setting) {
        "aac" => "audio/aac",
        _ => "audio/mpeg",
    };
    let (from, to) = range.unwrap_or((0, u64::MAX));
    let end = to.min(total.saturating_sub(1));
    if from > end {
        return reply(out, "416 Range Not Satisfiable");
    }
    let length = end - from + 1;
    if range.is_some() && !head {
        write!(
            out,
            "HTTP/1.1 206 Partial Content\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {from}-{end}/{total}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
        )?;
    } else {
        write!(
            out,
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
        )?;
    }
    if head {
        return Ok(());
    }
    file.seek(SeekFrom::Start(from))?;
    std::io::copy(&mut file.take(length), out)?;
    out.flush()
}

const WAV_HEADER: u64 = 44;

fn wav_header(channels: u16, rate: u32, data_len: u64) -> [u8; 44] {
    let block = u32::from(channels) * 4;
    let mut header = [0u8; 44];
    header[0..4].copy_from_slice(b"RIFF");
    header[4..8].copy_from_slice(&((data_len + 36).min(u64::from(u32::MAX)) as u32).to_le_bytes());
    header[8..16].copy_from_slice(b"WAVEfmt ");
    header[16..20].copy_from_slice(&16u32.to_le_bytes());
    header[20..22].copy_from_slice(&3u16.to_le_bytes());
    header[22..24].copy_from_slice(&channels.to_le_bytes());
    header[24..28].copy_from_slice(&rate.to_le_bytes());
    header[28..32].copy_from_slice(&(rate * block).to_le_bytes());
    header[32..34].copy_from_slice(&(block as u16).to_le_bytes());
    header[34..36].copy_from_slice(&32u16.to_le_bytes());
    header[36..40].copy_from_slice(b"data");
    header[40..44].copy_from_slice(&(data_len.min(u64::from(u32::MAX)) as u32).to_le_bytes());
    header
}

fn serve_pcm(
    out: &mut TcpStream,
    db: &Database,
    id: &str,
    setting: &QualitySetting,
    range: Option<(u64, u64)>,
    head: bool,
) -> std::io::Result<bool> {
    let other = |error: anyhow::Error| std::io::Error::other(format!("{error:#}"));
    let reader = shared_source(db, id, setting).map_err(other)?;
    let decoder = crate::data::metadata::open_remote_decoder(reader).map_err(other)?;
    serve_decoded(out, decoder, range, head)
}

fn serve_decoded<S: Source<Item = f32>>(
    out: &mut TcpStream,
    mut decoder: S,
    range: Option<(u64, u64)>,
    head: bool,
) -> std::io::Result<bool> {
    let channels = decoder.channels().get();
    let rate = decoder.sample_rate().get();
    let Some(duration) = decoder.total_duration().filter(|_| channels <= 2) else {
        tracing::debug!("proxy pcm unavailable, passing the original through");
        return Ok(false);
    };
    let block = u64::from(channels) * 4;
    let frames = (duration.as_secs_f64() * f64::from(rate)).round() as u64;
    let data_len = frames * block;
    let total = WAV_HEADER + data_len;
    tracing::debug!("proxy pcm channels={channels} rate={rate} frames={frames} total={total}");

    let (from, to) = range.unwrap_or((0, u64::MAX));
    let end = to.min(total.saturating_sub(1));
    if from > end {
        reply(out, "416 Range Not Satisfiable")?;
        return Ok(true);
    }
    let length = end - from + 1;
    if range.is_some() && !head {
        write!(
            out,
            "HTTP/1.1 206 Partial Content\r\nContent-Type: audio/wav\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {from}-{end}/{total}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
        )?;
    } else {
        write!(
            out,
            "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nAccept-Ranges: bytes\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
        )?;
    }
    if head {
        return Ok(true);
    }

    let mut left = length;
    let mut at = from;
    if at < WAV_HEADER {
        let header = wav_header(channels, rate, data_len);
        let take = (WAV_HEADER - at).min(left);
        out.write_all(&header[at as usize..(at + take) as usize])?;
        left -= take;
        at += take;
    }
    if left == 0 {
        return Ok(true);
    }
    let data_at = at - WAV_HEADER;
    let frame = data_at / block;
    let mut skip = (data_at % block) as usize;
    if frame > 0 {
        let to = Duration::from_secs_f64(frame as f64 / f64::from(rate));
        decoder
            .try_seek(to)
            .map_err(|error| std::io::Error::other(format!("seek failed: {error}")))?;
    }
    let mut bytes = Vec::with_capacity(64 * 1024);
    while left > 0 {
        bytes.clear();
        for sample in decoder.by_ref().take(16 * 1024) {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        if bytes.is_empty() {
            bytes.resize(left.min(64 * 1024) as usize + skip, 0);
        }
        let slice = &bytes[skip.min(bytes.len())..];
        skip = 0;
        let take = slice.len().min(left as usize);
        out.write_all(&slice[..take])?;
        left -= take as u64;
    }
    out.flush()?;
    Ok(true)
}

fn path_format(setting: &QualitySetting) -> &str {
    if setting.is_original() {
        "mp3"
    } else {
        &setting.format
    }
}

fn pump(body: &mut Box<dyn Read + Send>, out: &mut TcpStream, limit: u64) -> std::io::Result<()> {
    let mut buffer = vec![0u8; 64 * 1024];
    let mut left = limit;
    while left > 0 {
        let want = buffer.len().min(left.min(usize::MAX as u64) as usize);
        let read = body.read(&mut buffer[..want])?;
        if read == 0 {
            break;
        }
        out.write_all(&buffer[..read])?;
        left -= read as u64;
    }
    out.flush()
}

#[cfg(test)]
mod harness {
    use super::*;

    #[test]
    #[ignore]
    fn serve_flac_as_wav_for_manual_testing() {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new("vleer_core=debug"))
            .try_init();
        let path = std::env::var("PCM_FILE").unwrap();
        let port = std::env::var("PCM_PORT").unwrap();
        let seconds = std::env::var("PCM_SECONDS").map_or(300, |value| value.parse().unwrap());
        let listener = TcpListener::bind(format!("127.0.0.1:{port}")).unwrap();
        listener.set_nonblocking(false).unwrap();
        let started = std::time::Instant::now();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let path = path.clone();
                std::thread::spawn(move || {
                    let mut out = stream.try_clone().unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut range = None;
                    let mut method = String::new();
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    method.push_str(line.split_whitespace().next().unwrap_or_default());
                    loop {
                        line.clear();
                        if reader.read_line(&mut line).unwrap() <= 2 {
                            break;
                        }
                        if let Some(value) = line.to_ascii_lowercase().strip_prefix("range:") {
                            range = parse_range(value);
                        }
                    }
                    let decoder = crate::data::metadata::open_decoder(&path).unwrap();
                    let result = serve_decoded(&mut out, decoder, range, method == "HEAD");
                    eprintln!("served {method} {range:?} -> {result:?}");
                });
            }
        });
        while started.elapsed() < Duration::from_secs(seconds) {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}
