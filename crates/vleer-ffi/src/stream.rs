use std::time::Duration;

use parking_lot::Mutex;
use vleer_core::media::decoded::DecodedStream;

#[derive(uniffi::Object)]
pub struct AudioStream {
    inner: Mutex<DecodedStream>,
    channels: u32,
    sample_rate: u32,
}

impl AudioStream {
    pub(crate) fn new(stream: DecodedStream) -> Self {
        Self {
            channels: u32::from(stream.channels()),
            sample_rate: stream.sample_rate(),
            inner: Mutex::new(stream),
        }
    }
}

#[uniffi::export]
impl AudioStream {
    pub fn channels(&self) -> u32 {
        self.channels
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn read(&self, max_samples: u32) -> Vec<f32> {
        let mut out = Vec::with_capacity(max_samples as usize);
        self.inner.lock().read(&mut out, max_samples as usize);
        out
    }

    pub fn read_bytes(&self, max_samples: u32) -> Vec<u8> {
        self.read(max_samples)
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect()
    }

    pub fn seek(&self, seconds: f64) -> bool {
        self.inner
            .lock()
            .seek(Duration::from_secs_f64(seconds.max(0.0)))
    }
}
