use rodio::Source;
use rodio::source::SeekError;
use std::num::NonZero;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

const RAMP_SECS: f32 = 0.012;
const SEEK_BLEND_SECS: f32 = 0.006;
const NORM_RAMP_SECS: f32 = 0.5;
const LIMIT_KNEE: f32 = 0.9;

fn soft_limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= LIMIT_KNEE {
        return x;
    }
    let room = 1.0 - LIMIT_KNEE;
    (LIMIT_KNEE + room * ((a - LIMIT_KNEE) / room).tanh()).copysign(x)
}

pub struct GainControl {
    volume: AtomicU32,
    muted: AtomicBool,
    silent: AtomicBool,
}

impl GainControl {
    pub fn new(volume: f32, muted: bool) -> Arc<Self> {
        Arc::new(Self {
            volume: AtomicU32::new(volume.to_bits()),
            muted: AtomicBool::new(muted),
            silent: AtomicBool::new(muted),
        })
    }

    pub fn set_volume(&self, volume: f32) {
        self.volume.store(volume.to_bits(), Ordering::Relaxed);
    }

    pub fn set_muted(&self, muted: bool) {
        if !muted {
            self.silent.store(false, Ordering::Relaxed);
        }
        self.muted.store(muted, Ordering::Relaxed);
    }

    pub fn is_silent(&self) -> bool {
        self.silent.load(Ordering::Relaxed)
    }

    fn target(&self) -> f32 {
        if self.muted.load(Ordering::Relaxed) {
            0.0
        } else {
            f32::from_bits(self.volume.load(Ordering::Relaxed))
        }
    }
}

pub struct Normalization(AtomicU32);

impl Normalization {
    pub fn new(gain: f32) -> Arc<Self> {
        Arc::new(Self(AtomicU32::new(gain.to_bits())))
    }

    pub fn set(&self, gain: f32) {
        self.0.store(gain.to_bits(), Ordering::Relaxed);
    }

    fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }
}

pub struct GainSource<I> {
    input: I,
    control: Arc<GainControl>,
    normalization: Arc<Normalization>,
    continuing: bool,
    current: f32,
    target: f32,
    step: f32,
    ramp_frames: f32,
    norm_current: f32,
    norm_step: f32,
    channels: usize,
    channel: usize,
    held: Vec<f32>,
    blend_total: u32,
    blend_left: u32,
}

impl<I: Source<Item = f32>> GainSource<I> {
    pub fn new(input: I, control: Arc<GainControl>, normalization: Arc<Normalization>) -> Self {
        let rate = input.sample_rate().get() as f32;
        let channels = input.channels().get() as usize;
        let norm = normalization.get();
        Self {
            input,
            control,
            normalization,
            continuing: false,
            current: 0.0,
            target: 0.0,
            step: 0.0,
            ramp_frames: (rate * RAMP_SECS).max(1.0),
            norm_current: norm,
            norm_step: 1.0 / (rate * NORM_RAMP_SECS).max(1.0),
            channels,
            channel: 0,
            held: vec![0.0; channels],
            blend_total: (rate * SEEK_BLEND_SECS).max(1.0) as u32,
            blend_left: 0,
        }
    }

    pub fn continuing(mut self) -> Self {
        self.continuing = true;
        self
    }
}

impl<I: Source<Item = f32>> Iterator for GainSource<I> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.channel == 0 {
            let target = self.control.target();

            if self.continuing {
                self.continuing = false;
                self.current = target;
                self.target = target;
            }
            if target != self.target {
                self.target = target;
                self.step = (target - self.current).abs() / self.ramp_frames;
            }
            let delta = target - self.current;
            if delta.abs() <= self.step {
                self.current = target;
            } else {
                self.current += self.step * delta.signum();
            }
            let norm_target = self.normalization.get();
            let norm_delta = norm_target - self.norm_current;
            if norm_delta.abs() <= self.norm_step {
                self.norm_current = norm_target;
            } else {
                self.norm_current += self.norm_step * norm_delta.signum();
            }
            self.control
                .silent
                .store(self.current == 0.0 && target == 0.0, Ordering::Relaxed);
        }

        let sample = self.input.next()?;
        let mut out = sample * self.current * self.norm_current;

        if self.blend_left > 0 {
            let t = 1.0 - self.blend_left as f32 / self.blend_total as f32;
            out = self.held[self.channel] * (1.0 - t) + out * t;
        }
        self.held[self.channel] = out;

        self.channel += 1;
        if self.channel == self.channels {
            self.channel = 0;
            self.blend_left = self.blend_left.saturating_sub(1);
        }
        Some(soft_limit(out))
    }
}

impl<I: Source<Item = f32>> Source for GainSource<I> {
    fn current_span_len(&self) -> Option<usize> {
        self.input.current_span_len()
    }

    fn channels(&self) -> NonZero<u16> {
        self.input.channels()
    }

    fn sample_rate(&self) -> NonZero<u32> {
        self.input.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.input.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.input.try_seek(pos)?;
        self.blend_left = self.blend_total;
        Ok(())
    }
}

#[derive(Default)]
pub struct HandoffState {
    started: AtomicBool,
    cancelled: AtomicBool,
}

impl HandoffState {
    pub fn started(&self) -> bool {
        self.started.load(Ordering::SeqCst)
    }

    pub fn cancel(&self) -> bool {
        self.cancelled.store(true, Ordering::SeqCst);
        !self.started()
    }
}

pub struct Handoff<I> {
    input: I,
    state: Arc<HandoffState>,
}

impl<I: Source<Item = f32>> Handoff<I> {
    pub fn new(input: I, state: Arc<HandoffState>) -> Self {
        Self { input, state }
    }
}

impl<I: Source<Item = f32>> Iterator for Handoff<I> {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if !self.state.started() {
            if self.state.cancelled.load(Ordering::SeqCst) {
                return None;
            }
            self.state.started.store(true, Ordering::SeqCst);
        }
        self.input.next()
    }
}

impl<I: Source<Item = f32>> Source for Handoff<I> {
    fn current_span_len(&self) -> Option<usize> {
        self.input.current_span_len()
    }

    fn channels(&self) -> NonZero<u16> {
        self.input.channels()
    }

    fn sample_rate(&self) -> NonZero<u32> {
        self.input.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.input.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        self.input.try_seek(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;

    #[test]
    fn a_fade_takes_the_same_time_at_a_low_volume() {
        let rate = NonZero::new(1000).unwrap();
        let input = SamplesBuffer::new(NonZero::new(1).unwrap(), rate, vec![1.0; 100]);
        let control = GainControl::new(0.01, false);
        let mut source = GainSource::new(input, control.clone(), Normalization::new(1.0));

        let fade_in: Vec<f32> = source.by_ref().take(20).collect();
        control.set_muted(true);
        let fade_out: Vec<f32> = source.take(20).collect();

        let ramping = |samples: &[f32]| {
            samples
                .iter()
                .filter(|sample| **sample > 0.0 && **sample < 0.0099)
                .count()
        };
        assert!(ramping(&fade_in) >= 10, "{fade_in:?}");
        assert!(ramping(&fade_out) >= 10, "{fade_out:?}");
        assert_eq!(fade_in[19], 0.01);
        assert_eq!(fade_out[19], 0.0);
    }

    fn queued(cancel: bool) -> (Vec<f32>, bool) {
        let mono = NonZero::new(1).unwrap();
        let rate = NonZero::new(1000).unwrap();
        let (mixer, output) = rodio::mixer::mixer(mono, rate);
        let player = rodio::Player::connect_new(&mixer);
        let control = GainControl::new(0.5, false);
        let first = SamplesBuffer::new(mono, rate, vec![1.0; 100]);
        let second = SamplesBuffer::new(mono, rate, vec![1.0; 100]);
        let state = Arc::new(HandoffState::default());
        player.append(GainSource::new(
            first,
            control.clone(),
            Normalization::new(1.0),
        ));
        player.append(Handoff::new(
            GainSource::new(second, control, Normalization::new(0.5)).continuing(),
            state.clone(),
        ));
        if cancel {
            state.cancel();
        }
        let samples = output.take(200).collect();
        (samples, state.started())
    }

    #[test]
    fn a_queued_song_follows_without_a_gap_or_fade() {
        let (samples, started) = queued(false);

        assert!(started);
        assert!(
            samples[20..].iter().all(|sample| *sample > 0.0),
            "{samples:?}"
        );
        assert_eq!(samples[99], 0.5);
        assert_eq!(samples[100], 0.25, "{samples:?}");
        assert_eq!(samples[199], 0.25);
    }

    #[test]
    fn a_cancelled_queued_song_is_never_heard() {
        let (samples, started) = queued(true);

        assert!(!started);
        assert!(
            samples[100..].iter().all(|sample| *sample == 0.0),
            "{samples:?}"
        );
    }
}
