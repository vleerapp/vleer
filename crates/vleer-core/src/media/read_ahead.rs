use parking_lot::{Condvar, Mutex};
use rodio::source::{SeekError, Source};
use rodio::{ChannelCount, Sample, SampleRate};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tracing::debug;

const CHUNK_FRAMES: usize = 2048;
const START_SECS: f64 = 0.25;

#[derive(Clone, Copy)]
pub struct Buffering {
    capacity_secs: f64,
    rebuffer_secs: f64,
}

impl Buffering {
    pub const LOCAL: Self = Self {
        capacity_secs: 4.0,
        rebuffer_secs: 1.0,
    };
    pub const REMOTE: Self = Self {
        capacity_secs: 20.0,
        rebuffer_secs: 3.0,
    };
}

#[derive(Default)]
struct State {
    chunks: VecDeque<Vec<Sample>>,
    len: usize,
    seek: Option<Duration>,
    ended: bool,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Clone)]
pub struct Silence {
    samples: Arc<AtomicU64>,
    per_second: f64,
}

impl Silence {
    pub fn elapsed(&self) -> Duration {
        Duration::from_secs_f64(self.samples.load(Ordering::Relaxed) as f64 / self.per_second)
    }
}

pub struct ReadAhead {
    shared: Arc<Shared>,
    current: std::vec::IntoIter<Sample>,
    channels: ChannelCount,
    sample_rate: SampleRate,
    duration: Option<Duration>,
    silence: Silence,
    waiting_for: usize,
    rebuffer: usize,
    padding: usize,
    frame_offset: usize,
}

fn fill<S: Source>(shared: &Shared, mut source: S, chunk: usize, capacity: usize) {
    loop {
        let seek = {
            let mut state = shared.state.lock();
            while !state.closed && state.seek.is_none() && (state.ended || state.len >= capacity) {
                shared.changed.wait(&mut state);
            }
            if state.closed {
                return;
            }
            state.seek
        };
        if let Some(position) = seek {
            if let Err(e) = source.try_seek(position) {
                debug!("Seek failed: {e}");
            }
            let mut state = shared.state.lock();
            if state.seek == seek {
                state.seek = None;
            }
            continue;
        }
        let samples: Vec<Sample> = source.by_ref().take(chunk).collect();
        let mut state = shared.state.lock();
        if state.seek.is_some() {
            continue;
        }
        state.ended = samples.len() < chunk;
        if !samples.is_empty() {
            state.len += samples.len();
            state.chunks.push_back(samples);
        }
    }
}

impl ReadAhead {
    pub fn new<S: Source + Send + 'static>(
        source: S,
        buffering: Buffering,
    ) -> std::io::Result<Self> {
        let channels = source.channels();
        let sample_rate = source.sample_rate();
        let duration = source.total_duration();
        let width = channels.get() as usize;
        let per_second = sample_rate.get() as f64 * width as f64;
        let samples_for = |seconds: f64| (seconds * per_second) as usize;
        let chunk = CHUNK_FRAMES * width;
        let capacity = samples_for(buffering.capacity_secs);
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        std::thread::Builder::new()
            .name("read-ahead".into())
            .spawn(move || fill(&worker, source, chunk, capacity))?;
        Ok(Self {
            shared,
            current: Vec::new().into_iter(),
            channels,
            sample_rate,
            duration,
            silence: Silence {
                samples: Arc::default(),
                per_second,
            },
            waiting_for: samples_for(START_SECS),
            rebuffer: samples_for(buffering.rebuffer_secs),
            padding: 0,
            frame_offset: 0,
        })
    }

    pub fn silence(&self) -> Silence {
        self.silence.clone()
    }

    fn emit(&mut self, sample: Sample) -> Option<Sample> {
        self.frame_offset = (self.frame_offset + 1) % self.channels.get() as usize;
        Some(sample)
    }

    fn silent(&mut self) -> Option<Sample> {
        self.silence.samples.fetch_add(1, Ordering::Relaxed);
        self.emit(0.0)
    }
}

impl Iterator for ReadAhead {
    type Item = Sample;

    fn next(&mut self) -> Option<Sample> {
        if self.padding > 0 {
            self.padding -= 1;
            return self.silent();
        }
        if let Some(sample) = self.current.next() {
            return self.emit(sample);
        }
        let mut state = self.shared.state.lock();
        let ready = state.seek.is_none()
            && (state.ended || (state.len > 0 && state.len >= self.waiting_for));
        if ready {
            let chunk = state.chunks.pop_front()?;
            state.len -= chunk.len();
            drop(state);
            self.shared.changed.notify_all();
            self.waiting_for = 0;
            self.current = chunk.into_iter();
            let sample = self.current.next()?;
            return self.emit(sample);
        }
        drop(state);
        self.shared.changed.notify_all();
        if self.waiting_for == 0 {
            self.waiting_for = self.rebuffer;
            debug!("playback ran out of audio, buffering");
        }
        self.padding = self.channels.get() as usize - 1;
        self.silent()
    }
}

impl Source for ReadAhead {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        self.channels
    }

    fn sample_rate(&self) -> SampleRate {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        self.duration
    }

    fn try_seek(&mut self, position: Duration) -> Result<(), SeekError> {
        {
            let mut state = self.shared.state.lock();
            state.seek = Some(position);
            state.chunks.clear();
            state.len = 0;
            state.ended = false;
        }
        self.shared.changed.notify_all();
        let width = self.channels.get() as usize;
        self.current = Vec::new().into_iter();
        self.padding = (width - self.frame_offset) % width;
        self.waiting_for = (START_SECS * self.silence.per_second) as usize;
        self.silence.samples.store(0, Ordering::Relaxed);
        Ok(())
    }
}

impl Drop for ReadAhead {
    fn drop(&mut self) {
        self.shared.state.lock().closed = true;
        self.shared.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;
    use std::num::NonZero;

    fn source(samples: Vec<Sample>) -> ReadAhead {
        ReadAhead::new(
            SamplesBuffer::new(
                NonZero::new(2).unwrap(),
                NonZero::new(1000).unwrap(),
                samples,
            ),
            Buffering::LOCAL,
        )
        .unwrap()
    }

    fn audible(reader: &mut ReadAhead) -> Vec<Sample> {
        reader.filter(|sample| *sample != 0.0).collect()
    }

    #[test]
    fn every_sample_arrives_in_order_and_the_source_ends() {
        let samples: Vec<Sample> = (1..=50_000).map(|i| i as Sample).collect();
        assert_eq!(audible(&mut source(samples.clone())), samples);
    }

    #[test]
    fn seeking_drops_what_was_buffered_and_keeps_channels_aligned() {
        let samples: Vec<Sample> = (1..=50_000).map(|i| i as Sample).collect();
        let mut reader = source(samples.clone());
        while reader.next() == Some(0.0) {}
        reader.try_seek(Duration::from_secs(10)).unwrap();
        assert_eq!(reader.next(), Some(0.0));
        assert_eq!(audible(&mut reader), &samples[20_000..]);
    }
}
