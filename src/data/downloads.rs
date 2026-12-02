use crate::data::config::{Config, QualitySetting};
use crate::data::db::Database;
use crate::data::models::{Cuid, PendingDownload};
use crate::data::streaming::{StreamQuality, client_for, quality_for};
use crate::data::subsonic::Client;
use crate::ui::components::context_menu::{BackgroundUiEvent, BackgroundUiNotifier};
use crate::ui::layout::navbar;
use anyhow::{Context, Result, anyhow, bail};
use gpui::{App, BackgroundExecutor, Global};
use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tracing::{info, warn};
use xxhash_rust::xxh3::xxh3_128;

const CHUNK: u64 = 4 * 1024 * 1024;
const STATUS_KEY: &str = "downloads";

pub fn downloads_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("vleer")
        .join("downloads")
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

pub fn download_to(
    client: &Client,
    remote_id: &str,
    quality: Option<&StreamQuality>,
    expected: Option<u64>,
    destination: &Path,
) -> Result<u64> {
    let transcode = quality.map(|quality| (quality.format.as_str(), quality.bitrate));
    let part = destination.with_extension("part");
    let _ = std::fs::remove_file(&part);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)?;
    let outcome = (|| -> Result<u64> {
        let copy = |reader: &mut dyn Read, file: &mut File| -> Result<u64> {
            let mut written = 0u64;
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
            }
        };
        let mut response = client.stream_open(remote_id, Some((0, CHUNK - 1)), transcode)?;
        let total = response.total;
        let ranged = response.ranged;
        let mut written = copy(&mut response.reader, &mut file)?;
        if !ranged && expected.is_some_and(|expected| expected != written) {
            bail!("the download was cut short");
        }
        while written < total {
            let end = (written + CHUNK).min(total) - 1;
            let mut response = client.stream_open(remote_id, Some((written, end)), transcode)?;
            if !response.ranged || response.start != written {
                bail!("the server stopped honouring range requests");
            }
            if copy(&mut response.reader, &mut file)? == 0 {
                bail!("the download was cut short");
            }
            written = file.stream_position()?;
        }
        file.flush()?;
        if written != total {
            bail!("the download was cut short");
        }
        Ok(written)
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
    executor: BackgroundExecutor,
    notifier: Option<BackgroundUiNotifier>,
    running: Arc<AtomicBool>,
}

impl Global for DownloadManager {}

impl DownloadManager {
    pub fn init(cx: &mut App) {
        let manager = Self {
            executor: cx.background_executor().clone(),
            notifier: cx.try_global::<BackgroundUiNotifier>().cloned(),
            running: Arc::default(),
        };
        let db = cx.global::<Database>().clone();
        let setting = cx.global::<Config>().get().servers.download.clone();
        let _ = std::fs::create_dir_all(downloads_dir());
        sweep_downloads(&db);
        manager.start(db, setting);
        cx.set_global(manager);
    }

    pub fn request(&self, db: Database, songs: Vec<Cuid>, setting: QualitySetting) {
        match db.request_downloads(&songs) {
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
            let left = db
                .pending_downloads()
                .map_or(1, |pending| pending.len().max(1));
            navbar::status().set(
                STATUS_KEY,
                format!("Downloading: {} left", left),
                Some(done as f32 / (done + left) as f32),
                crate::status::StatusColor::Accent,
            );
            match self.fetch_one(db, &download, setting) {
                Ok(()) => done += 1,
                Err(e) => {
                    warn!("download of song {} failed: {e:#}", download.song_id);
                    failed.insert(download.source_id.clone());
                    let _ = db.cancel_download_request(&download.source_id);
                }
            }
            if done.is_multiple_of(25) {
                db.refresh_origins();
                self.notify();
            }
        }
        navbar::status().clear(STATUS_KEY);
        db.refresh_origins();
        if done > 0 {
            info!("downloaded {done} songs");
            self.notify();
        }
    }

    fn fetch_one(
        &self,
        db: &Database,
        download: &PendingDownload,
        setting: &QualitySetting,
    ) -> Result<()> {
        let client = client_for(db, &download.choice)?;
        let quality = quality_for(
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
        )
        .with_context(|| format!("downloading {}", download.choice.remote_id))?;
        let bitrate = quality
            .map(|quality| quality.bitrate as i32)
            .or(download.choice.bitrate);
        if !db.finish_download(&download.source_id, &name, bitrate)? {
            let _ = std::fs::remove_file(&destination);
        } else if db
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
        )
        .unwrap();

        assert_eq!(written, data.len() as u64);
        assert_eq!(std::fs::read(&target).unwrap(), data);
        assert!(!target.with_extension("part").exists());

        let other = dir.join("other.flac");
        let dead = download_to(&client("http://127.0.0.1:9"), "id", None, None, &other);
        assert!(dead.is_err());
        assert!(!other.exists() && !other.with_extension("part").exists());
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
                    scrobbles_lastfm: false,
                    scrobbles_listenbrainz: false,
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
}
