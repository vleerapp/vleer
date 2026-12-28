use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use rodio::Source;

use crate::data::config::QualitySetting;
use crate::data::db::Database;
use crate::data::metadata::SeekMap;
use crate::data::models::Cuid;
use crate::data::streaming::{AudioInfo, Prefetcher, Signal};
use crate::events::BackgroundUiNotifier;

struct SeekHelp {
    prefetcher: Prefetcher,
    map: SeekMap,
    duration: Duration,
}

pub struct DecodedStream {
    source: Box<dyn Source<Item = f32> + Send>,
    channels: u16,
    signal: Signal,
    seek_help: Option<SeekHelp>,
    measured: Option<AudioInfo>,
}

impl DecodedStream {
    fn wrap(source: Box<dyn Source<Item = f32> + Send>, bit_depth: Option<u8>) -> Self {
        let channels = source.channels().get();
        let sample_rate = source.sample_rate().get();
        Self {
            source,
            channels,
            signal: Signal {
                sample_rate,
                bit_depth,
            },
            seek_help: None,
            measured: None,
        }
    }

    pub fn open_file(path: &Path) -> Result<Self> {
        let file = path.to_string_lossy();
        let decoder = crate::data::metadata::open_decoder(&file)
            .with_context(|| format!("could not decode {}", path.display()))?;
        let bit_depth = crate::data::metadata::file_bit_depth(&file);
        Ok(Self::wrap(Box::new(decoder), bit_depth))
    }

    pub fn open_remote(
        db: &Database,
        song_id: &Cuid,
        setting: &QualitySetting,
        duration_ms: i32,
        measure_loudness: bool,
        notifier: Option<BackgroundUiNotifier>,
    ) -> Result<Self> {
        let reader = crate::data::streaming::open_remote(db, song_id, setting)
            .context("could not stream this song")?;
        if measure_loudness {
            crate::data::loudness::measure_when_streamed(
                &reader,
                db.clone(),
                song_id.clone(),
                notifier,
            );
        }
        let measured = reader.measured_info(duration_ms);
        let prefetcher = reader.prefetcher();
        let header = reader.fork();
        let (decoder, map) = crate::data::metadata::open_remote_decoder_with_map(reader)
            .context("could not decode the streamed audio")?;
        let duration = decoder.total_duration();
        let mut stream = Self::wrap(
            Box::new(decoder),
            crate::data::metadata::remote_bit_depth(header),
        );
        stream.seek_help = map.zip(duration).map(|(map, duration)| SeekHelp {
            prefetcher,
            map,
            duration,
        });
        stream.measured = measured;
        Ok(stream)
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn sample_rate(&self) -> u32 {
        self.signal.sample_rate
    }

    pub fn signal(&self) -> Signal {
        self.signal
    }

    pub fn measured_info(&self) -> Option<&AudioInfo> {
        self.measured.as_ref()
    }

    pub fn read(&mut self, out: &mut Vec<f32>, max: usize) {
        out.clear();
        out.extend(self.source.by_ref().take(max));
    }

    pub fn seek(&mut self, to: Duration) -> bool {
        if let Some(help) = &self.seek_help
            && !help.duration.is_zero()
        {
            let fraction = to.as_secs_f64() / help.duration.as_secs_f64();
            for (from, until) in help.map.probe_ranges(fraction) {
                help.prefetcher.fetch(from, until);
            }
        }
        self.source.try_seek(to).is_ok()
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use crate::data::models::SongSort;
    use rand::seq::SliceRandom;
    use std::time::Instant;

    fn audio_after(stream: &mut DecodedStream, seconds: f64) -> bool {
        let wanted =
            (f64::from(stream.sample_rate()) * f64::from(stream.channels()) * seconds) as usize;
        let mut got = 0;
        let mut out = Vec::new();
        while got < wanted {
            stream.read(&mut out, 4096);
            if out.is_empty() {
                return false;
            }
            got += out.len();
        }
        true
    }

    #[test]
    #[ignore]
    fn streams_songs_from_the_real_library() {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::new("vleer_core=debug"))
            .try_init();
        let db = Database::new(Path::new(&std::env::var("STREAMTEST_DB").unwrap())).unwrap();
        let count: usize = std::env::var("STREAMTEST_COUNT").map_or(8, |v| v.parse().unwrap());
        let format = std::env::var("STREAMTEST_FORMAT").ok();
        let setting = QualitySetting::default();
        let mut pool: Vec<_> = db
            .get_songs(None, SongSort::Default, true, 0, 5000)
            .unwrap()
            .into_iter()
            .filter(|song| {
                let Ok(Some(full)) = db.get_song(&song.id) else {
                    return false;
                };
                if full.file_path.is_some() {
                    return false;
                }
                let choices = db.remote_choices(&song.id).unwrap_or_default();
                let Some(choice) = choices.first() else {
                    return false;
                };
                format.as_deref().is_none_or(|wanted| {
                    choice
                        .format
                        .as_deref()
                        .is_some_and(|f| f.eq_ignore_ascii_case(wanted))
                })
            })
            .collect();
        pool.shuffle(&mut rand::rng());
        let mut failures = 0;
        for song in pool.into_iter().take(count) {
            let started = Instant::now();
            let mut stream = match DecodedStream::open_remote(
                &db,
                &song.id,
                &setting,
                song.duration,
                false,
                None,
            ) {
                Ok(stream) => stream,
                Err(error) => {
                    failures += 1;
                    eprintln!("RESULT open failed {}: {error:#}", song.title);
                    continue;
                }
            };
            let opened = started.elapsed();
            let played = audio_after(&mut stream, 0.3);
            let first = started.elapsed();
            let seek_started = Instant::now();
            let middle_target =
                Duration::from_secs(60).min(Duration::from_millis(song.duration.max(0) as u64 / 2));
            let middle = stream.seek(middle_target) && audio_after(&mut stream, 0.2);
            let middle_time = seek_started.elapsed();
            let end_target = Duration::from_millis(song.duration.max(0) as u64)
                .saturating_sub(Duration::from_secs(3));
            let end_started = Instant::now();
            let end = stream.seek(end_target) && audio_after(&mut stream, 0.2);
            let end_time = end_started.elapsed();
            if !played || !middle || !end {
                failures += 1;
            }
            eprintln!(
                "RESULT open={opened:.2?} audio={first:.2?} ok={played} seekMiddle={middle_time:.2?} ok={middle} seekEnd={end_time:.2?} ok={end} title={}",
                song.title
            );
        }
        assert_eq!(failures, 0);
    }
}
