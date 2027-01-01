use crate::data::config::QualitySetting;
use crate::data::db::Database;
use crate::data::models::{Cuid, PendingDownload, ServerKind};
use crate::data::streaming::{
    APPLE_PLAYABLE, StreamQuality, client_for, native_quality, quality_for,
};
use crate::data::subsonic::{Client, looks_like_error_body};
use crate::events::{BackgroundUiEvent, BackgroundUiNotifier};

use crate::executor::Executor;
use crate::update::download_progress;
use anyhow::{Context, Result, anyhow, bail};
use std::cell::Cell;
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tracing::{info, warn};
use xxhash_rust::xxh3::xxh3_128;

const CHUNK: u64 = 4 * 1024 * 1024;
const RETRIES: u32 = 5;
const CANCEL_CHECK: Duration = Duration::from_millis(250);
const STATUS_KEY: &str = "downloads";
const FAILED_STATUS_KEY: &str = "downloads.failed";

pub fn downloads_dir() -> PathBuf {
    crate::paths::data_dir().join("downloads")
}

fn full_cover(db: &Database, download: &PendingDownload) -> Option<Vec<u8>> {
    let cover = db.source_cover_id(&download.source_id)?;
    let server = &download.choice.server;
    let fetched = if server.kind == ServerKind::Apple {
        vleer_apple::full_cover(&cover)
    } else {
        client_for(db, &download.choice).and_then(|client| client.original_cover_art(&cover))
    };
    match fetched {
        Ok(bytes) => Some(bytes),
        Err(e) => {
            warn!(
                "could not fetch the full size cover for {}: {e:#}",
                download.song_id
            );
            None
        }
    }
}

fn extension_for(format: Option<&str>, quality: Option<&StreamQuality>) -> &'static str {
    if let Some(quality) = quality {
        return match quality.format.as_str() {
            "aac" => "aac",
            "mp3" => "mp3",
            _ => "opus",
        };
    }
    match format {
        Some("flac") => "flac",
        Some("mp3") => "mp3",
        Some("aac") | Some("alac") => "m4a",
        Some("vorbis") => "ogg",
        Some("opus") => "opus",
        Some("wav") => "wav",
        Some("aiff") => "aiff",
        Some("wavpack") => "wv",
        _ => "audio",
    }
}

pub fn file_name(download: &PendingDownload, quality: Option<&StreamQuality>) -> String {
    let key = format!(
        "{}\u{1f}{}\u{1f}{}",
        download.choice.server.id,
        download.choice.remote_id,
        quality.map_or_else(String::new, |q| format!("{}{}", q.format, q.bitrate))
    );
    format!(
        "{:032x}.{}",
        xxh3_128(key.as_bytes()),
        extension_for(download.choice.format.as_deref(), quality)
    )
}

fn apple_file_name(download: &PendingDownload, format: &str) -> String {
    let key = format!(
        "{}\u{1f}{}\u{1f}{}",
        download.choice.server.id, download.choice.remote_id, format
    );
    format!("{:032x}.m4a", xxh3_128(key.as_bytes()))
}

pub fn download_to(
    client: &Client,
    remote_id: &str,
    quality: Option<&StreamQuality>,
    expected: Option<u64>,
    destination: &Path,
    progress: &dyn Fn(u64, u64) -> bool,
) -> Result<u64> {
    let transcode = quality.map(|quality| (quality.format.as_str(), quality.bitrate));
    let part = destination.with_extension("part");
    let _ = std::fs::remove_file(&part);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)?;
    let cancelled = Cell::new(false);
    let outcome = (|| -> Result<u64> {
        let copy = |reader: &mut dyn Read, file: &mut File, total: u64| -> Result<u64> {
            let mut written = 0u64;
            let mut offset = file.stream_position()?;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = reader
                    .read(&mut buf)
                    .map_err(|_| anyhow!("the stream was interrupted"))?;
                if n == 0 {
                    return Ok(written);
                }
                file.write_all(&buf[..n])?;
                written += n as u64;
                offset += n as u64;
                if !progress(offset, total) {
                    cancelled.set(true);
                    bail!("the download was cancelled");
                }
            }
        };
        let mut total = 0u64;
        let mut furthest = 0u64;
        let mut failures = 0u32;
        loop {
            let from = file.stream_position()?;
            let end = match total {
                0 => from + CHUNK,
                total => (from + CHUNK).min(total),
            } - 1;
            let attempt = (|| -> Result<bool> {
                let mut response = client.stream_open(remote_id, Some((from, end)), transcode)?;
                total = response.total;
                if response.ranged {
                    if response.start != from {
                        bail!("the server stopped honouring range requests");
                    }
                    if copy(&mut response.reader, &mut file, total)? == 0 {
                        bail!("the download was cut short");
                    }
                    return Ok(file.stream_position()? >= total);
                }
                file.set_len(0)?;
                file.rewind()?;
                let written = copy(&mut response.reader, &mut file, total)?;
                if total == 0 {
                    let mut first = [0u8; 1];
                    let mut saved = File::open(&part)?;
                    let first = (saved.read(&mut first)? == 1).then_some(first[0]);
                    if written == 0 || looks_like_error_body(written, first) {
                        bail!("the server sent no audio");
                    }
                }
                if (total != 0 && written != total)
                    || expected.is_some_and(|expected| expected != written)
                {
                    bail!("the download was cut short");
                }
                Ok(true)
            })();
            let reached = file.stream_position()?;
            match attempt {
                Ok(true) => break,
                Ok(false) => {}
                Err(e) if cancelled.get() => return Err(e),
                Err(e) => {
                    failures = if reached > furthest { 1 } else { failures + 1 };
                    if failures >= RETRIES {
                        return Err(e);
                    }
                    warn!("download of {remote_id} interrupted at {reached} bytes: {e:#}");
                    std::thread::sleep(Duration::from_millis(400 * failures as u64));
                }
            }
            furthest = furthest.max(reached);
        }
        file.flush()?;
        Ok(file.stream_position()?)
    })();
    drop(file);
    match outcome {
        Ok(written) => {
            std::fs::rename(&part, destination)?;
            Ok(written)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

pub fn sweep_downloads(db: &Database) {
    let dir = downloads_dir();
    let Ok(referenced) = db.referenced_download_files() else {
        return;
    };
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".part") || !referenced.contains(&name) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub fn delete_files(files: &[String]) {
    let dir = downloads_dir();
    for file in files {
        let _ = std::fs::remove_file(dir.join(file));
    }
}

#[derive(Clone)]
pub struct DownloadManager {
    executor: Executor,
    notifier: Option<BackgroundUiNotifier>,
    running: Arc<AtomicBool>,
}

gpui_global!(DownloadManager);

impl DownloadManager {
    pub fn new(
        executor: Executor,
        notifier: Option<BackgroundUiNotifier>,
        db: Database,
        setting: QualitySetting,
    ) -> Self {
        let manager = Self {
            executor,
            notifier,
            running: Arc::default(),
        };
        let _ = std::fs::create_dir_all(downloads_dir());
        sweep_downloads(&db);
        manager.start(db, setting);
        manager
    }

    pub fn request(&self, db: Database, songs: Vec<Cuid>, setting: QualitySetting) {
        match db.request_downloads(&songs, APPLE_PLAYABLE) {
            Ok(0) => {}
            Ok(_) => self.start(db, setting),
            Err(e) => warn!("could not queue downloads: {e}"),
        }
    }

    pub fn remove(&self, db: &Database, songs: &[Cuid]) {
        let (db, songs, manager) = (db.clone(), songs.to_vec(), self.clone());
        self.executor
            .spawn(async move {
                match db.remove_song_downloads(&songs) {
                    Ok(files) => {
                        delete_files(&files);
                        manager.notify();
                    }
                    Err(e) => warn!("could not remove downloads: {e}"),
                }
            })
            .detach();
    }

    pub fn remove_all(&self, db: &Database) {
        let (db, manager) = (db.clone(), self.clone());
        self.executor
            .spawn(async move {
                match db.remove_all_downloads() {
                    Ok(files) => {
                        delete_files(&files);
                        manager.notify();
                    }
                    Err(e) => warn!("could not remove downloads: {e}"),
                }
            })
            .detach();
    }

    fn notify(&self) {
        if let Some(notifier) = &self.notifier {
            notifier.notify(BackgroundUiEvent::LibraryDataChanged);
        }
    }

    pub fn start(&self, db: Database, setting: QualitySetting) {
        if self.running.swap(true, Ordering::AcqRel) {
            return;
        }
        let manager = self.clone();
        self.executor
            .spawn(async move {
                manager.work(&db, &setting);
                manager.running.store(false, Ordering::Release);
                if db.pending_downloads().is_ok_and(|more| !more.is_empty()) {
                    manager.start(db, setting);
                }
            })
            .detach();
    }

    fn work(&self, db: &Database, setting: &QualitySetting) {
        let mut done = 0usize;
        let mut failed = HashSet::new();
        crate::status::status().clear(FAILED_STATUS_KEY);
        loop {
            let pending: Vec<PendingDownload> = db
                .pending_downloads()
                .unwrap_or_default()
                .into_iter()
                .filter(|download| !failed.contains(&download.source_id))
                .collect();
            let Some(download) = pending.into_iter().next() else {
                break;
            };
            let batch = db
                .download_batch()
                .ok()
                .filter(|(_, total)| *total > 1)
                .map(|(finished, total)| format!(" ({}/{total})", finished + 1));
            let checked = Cell::new(Instant::now());
            let progress = |current, total| {
                let (mut text, ratio) = download_progress(current, total);
                if let Some(batch) = &batch {
                    text.push_str(batch);
                }
                crate::status::status().set(
                    STATUS_KEY,
                    text,
                    ratio,
                    crate::status::StatusColor::Accent,
                );
                if checked.get().elapsed() < CANCEL_CHECK {
                    return true;
                }
                checked.set(Instant::now());
                db.is_download_requested(&download.source_id)
            };
            progress(0, 0);
            match self.fetch_one(db, &download, setting, &progress) {
                Ok(()) => {
                    done += 1;
                    if let Some(notifier) = &self.notifier {
                        notifier.notify(BackgroundUiEvent::DownloadFinished);
                    }
                }
                Err(_) if !db.is_download_requested(&download.source_id) => {}
                Err(e) => {
                    warn!("download of song {} failed: {e:#}", download.song_id);
                    failed.insert(download.source_id.clone());
                    let _ = db.cancel_download_request(&download.source_id);
                }
            }
        }
        crate::status::status().clear(STATUS_KEY);
        if let Err(e) = db.end_download_batch() {
            warn!("could not close the download batch: {e}");
        }
        if !failed.is_empty() {
            crate::status::status().set(
                FAILED_STATUS_KEY,
                format!("Downloads failed: {}", failed.len()),
                None,
                crate::status::StatusColor::Warning,
            );
        }
        if done > 0 {
            info!("downloaded {done} songs");
        }
    }

    fn fetch_one(
        &self,
        db: &Database,
        download: &PendingDownload,
        setting: &QualitySetting,
        progress: &dyn Fn(u64, u64) -> bool,
    ) -> Result<()> {
        let (name, bitrate, destination) = if download.choice.server.kind == ServerKind::Apple {
            let (name, destination) = self.fetch_apple(db, download, progress)?;
            (name, download.choice.bitrate, destination)
        } else {
            let client = client_for(db, &download.choice)?;
            let pick = if cfg!(target_os = "ios") {
                native_quality
            } else {
                quality_for
            };
            let quality = pick(
                setting,
                download.choice.format.as_deref(),
                download.choice.bitrate,
            );
            let name = file_name(download, quality.as_ref());
            let dir = downloads_dir();
            std::fs::create_dir_all(&dir)?;
            let destination = dir.join(&name);
            let expected = quality
                .is_none()
                .then_some(download.size)
                .flatten()
                .and_then(|size| u64::try_from(size).ok());
            download_to(
                &client,
                &download.choice.remote_id,
                quality.as_ref(),
                expected,
                &destination,
                progress,
            )
            .with_context(|| format!("downloading {}", download.choice.remote_id))?;
            let bitrate = quality
                .map(|quality| quality.bitrate as i32)
                .or(download.choice.bitrate);
            (name, bitrate, destination)
        };
        if !db.finish_download(&download.source_id, &name, bitrate)? {
            let _ = std::fs::remove_file(&destination);
            return Ok(());
        }
        db.mark_downloaded(&download.song_id);
        if let Err(e) = crate::data::metadata::write_download_metadata(
            db,
            &download.song_id,
            &destination,
            full_cover(db, download),
        ) {
            warn!("could not write metadata for {}: {e:#}", download.song_id);
        }
        if db
            .get_song(&download.song_id)?
            .is_some_and(|song| song.lufs.is_none())
        {
            crate::data::loudness::measure_downloaded(
                db.clone(),
                download.song_id.clone(),
                destination,
                self.notifier.clone(),
            );
        }
        Ok(())
    }

    #[cfg(apple_playback)]
    fn fetch_apple(
        &self,
        db: &Database,
        download: &PendingDownload,
        progress: &dyn Fn(u64, u64) -> bool,
    ) -> Result<(String, PathBuf)> {
        let dir = downloads_dir();
        std::fs::create_dir_all(&dir)?;
        let part = dir.join(format!("{}.part", Cuid::new()));
        let outcome =
            crate::data::apple_stream::download(db, &download.choice.remote_id, &part, progress)
                .with_context(|| format!("downloading {}", download.choice.remote_id));
        match outcome {
            Ok(format) => {
                let name = apple_file_name(download, format);
                let destination = dir.join(&name);
                std::fs::rename(&part, &destination)?;
                Ok((name, destination))
            }
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                Err(e)
            }
        }
    }

    #[cfg(not(apple_playback))]
    fn fetch_apple(
        &self,
        _db: &Database,
        _download: &PendingDownload,
        _progress: &dyn Fn(u64, u64) -> bool,
    ) -> Result<(String, PathBuf)> {
        bail!("{}", crate::data::streaming::APPLE_UNAVAILABLE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::streaming::testing::{audio, serve};
    use crate::data::subsonic::{AuthKind, ServerInfo};

    fn client(url: &str) -> Client {
        Client::new(url, AuthKind::Token, "me", "pw", ServerInfo::default()).unwrap()
    }

    #[test]
    fn a_download_arrives_complete_in_ranged_chunks_and_replaces_nothing_on_failure() {
        let data = audio(9_500_000);
        let dir = std::env::temp_dir().join(format!("vleer_download_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("song.flac");

        let written = download_to(
            &client(&serve(data.clone(), true)),
            "id",
            None,
            None,
            &target,
            &|_, _| true,
        )
        .unwrap();

        assert_eq!(written, data.len() as u64);
        assert_eq!(std::fs::read(&target).unwrap(), data);
        assert!(!target.with_extension("part").exists());

        let other = dir.join("other.flac");
        let dead = download_to(
            &client("http://127.0.0.1:9"),
            "id",
            None,
            None,
            &other,
            &|_, _| true,
        );
        assert!(dead.is_err());
        assert!(!other.exists() && !other.with_extension("part").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_download_resumes_where_the_connection_dropped() {
        use std::io::{BufRead, BufReader};
        let data = audio(1_000_000);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let served = data.clone();
        std::thread::spawn(move || {
            for (attempt, stream) in listener.incoming().flatten().enumerate() {
                let mut reader = BufReader::new(stream);
                let mut from = 0usize;
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 2 {
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        from = value.split_once('-').unwrap().0.parse().unwrap();
                    }
                    line.clear();
                }
                let out = reader.get_mut();
                let last = served.len() - 1;
                let _ = write!(
                    out,
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{last}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    served.len(),
                    served.len() - from
                );
                let until = if attempt == 0 { 400_000 } else { served.len() };
                let _ = out.write_all(&served[from..until]);
            }
        });
        let dir = std::env::temp_dir().join(format!("vleer_resume_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("song.flac");

        download_to(&client(&url), "id", None, None, &target, &|_, _| true).unwrap();

        assert_eq!(std::fs::read(&target).unwrap(), data);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_cancelled_download_stops_at_once_and_leaves_nothing() {
        let dir = std::env::temp_dir().join(format!("vleer_cancel_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("song.flac");
        let calls = Cell::new(0);

        let result = download_to(
            &client(&serve(audio(1_000_000), true)),
            "id",
            None,
            None,
            &target,
            &|_, _| {
                calls.set(calls.get() + 1);
                false
            },
        );

        assert!(result.is_err());
        assert_eq!(calls.get(), 1);
        assert!(!target.exists() && !target.with_extension("part").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn file_names_depend_on_the_quality_and_never_on_the_server_supplied_id() {
        let download = |remote: &str| PendingDownload {
            source_id: Cuid::new(),
            song_id: Cuid::new(),
            size: None,
            choice: crate::data::models::RemoteChoice {
                server: crate::data::models::Server {
                    id: Cuid::from("server".to_string()),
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
                remote_id: remote.to_string(),
                format: Some("flac".into()),
                bitrate: None,
            },
        };
        let evil = download("../../etc/passwd");
        let name = file_name(&evil, None);
        assert!(!name.contains('/') && !name.contains(".."), "{name}");
        assert!(name.ends_with(".flac"));
        let opus = StreamQuality {
            format: "opus".into(),
            bitrate: 128,
        };
        assert_ne!(name, file_name(&evil, Some(&opus)));
        assert!(file_name(&evil, Some(&opus)).ends_with(".opus"));
        assert_eq!(name, file_name(&download("../../etc/passwd"), None));
    }

    #[test]
    #[ignore = "needs a signed-in FairPlay session"]
    fn live_apple_download_goes_through_the_queue() {
        use crate::data::models::RemoteSong;
        use crate::executor::Executor;
        use lofty::file::TaggedFileExt;
        use lofty::tag::Accessor;

        let dir = std::env::temp_dir().join(format!("vleer_apple_queue_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let session = dirs::data_dir().unwrap().join("am-dl/session");
        fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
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
        if session.exists() {
            copy_tree(&session, &dir.join("fairplay/session")).unwrap();
        }
        crate::paths::set_data_dir(dir.clone());
        let db = Database::new(&dir.join("library.db")).unwrap();
        let apple = Cuid::new();
        db.add_apple_server(&apple, "Apple Music", None).unwrap();
        db.apply_server_listing(
            &apple,
            &[RemoteSong {
                id: "1884145093".to_string(),
                title: "Dawn".to_string(),
                artists: vec!["Ellis".to_string()],
                album: Some("Dawn".to_string()),
                album_id: Some("remote-Dawn".to_string()),
                duration: 180_000,
                cover_id: Some("https://is1-ssl.mzstatic.com/image/thumb/Music115/v4/e8/43/5f/e8435ffa-b6b9-b171-40ab-4ff3959ab661/886443919266.jpg/600x600bb.jpg".to_string()),
                ..Default::default()
            }],
            false,
            None,
            None,
        )
        .unwrap();
        db.rebuild_search_index();
        let song_id = db
            .get_song_ids("", crate::data::models::SongSort::Default, true, 0)
            .unwrap()
            .into_iter()
            .next()
            .unwrap();
        let mut jpeg = Vec::new();
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80);
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            4,
            4,
            image::Rgb([200, 100, 50]),
        ))
        .write_with_encoder(encoder)
        .unwrap();
        db.store_song_image(&song_id, "cover", Some(&jpeg)).unwrap();
        db.upsert_lyrics(&song_id, "lrclib", true, false, "[00:01.00]line\n")
            .unwrap();
        let setting = QualitySetting {
            format: "original".into(),
            bitrate: 128,
        };
        let manager = DownloadManager::new(Executor::new(), None, db.clone(), setting.clone());
        manager.request(db.clone(), vec![song_id.clone()], setting);
        let mut file = None;
        for _ in 0..120 {
            file = db.downloaded_file(&song_id).unwrap();
            if file.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let file = file.expect("the apple download did not finish");
        assert!(file.ends_with(".m4a"));
        let path = dir.join("downloads").join(&file);
        let data = std::fs::read(&path).unwrap();
        assert!(data.len() > 1_000_000, "only {} bytes arrived", data.len());
        assert_eq!(&data[4..8], b"ftyp");
        assert!(data.windows(4).any(|tag| tag == b"moov"));
        assert!(data.windows(4).any(|tag| tag == b"mdat"));
        assert!(!data.windows(4).any(|tag| tag == b"moof"));
        crate::data::metadata::open_decoder(path.to_str().unwrap()).expect("downloaded file");
        let tagged = lofty::read_from_path(&path).expect("tags");
        let tag = tagged.primary_tag().expect("primary tag");
        assert_eq!(tag.title().as_deref(), Some("Dawn"));
        assert_eq!(tag.artist().as_deref(), Some("Ellis"));
        assert_eq!(tag.album().as_deref(), Some("Dawn"));
        assert_eq!(tag.pictures().len(), 1);
        let cover = image::load_from_memory(tag.pictures()[0].data()).unwrap();
        assert!(
            cover.width() > 600,
            "cover is only {}px wide",
            cover.width()
        );
        let lyrics = tag
            .get_string(lofty::tag::ItemKey::Lyrics)
            .or_else(|| tag.get_string(lofty::tag::ItemKey::UnsyncLyrics));
        assert_eq!(lyrics, Some("[00:01.00]line\n"));
        assert_eq!(db.song_origin(&song_id).downloaded, 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
