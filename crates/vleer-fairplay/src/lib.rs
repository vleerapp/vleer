pub mod media;

#[cfg(fairplay_backend)]
mod backend;
#[cfg(fairplay_backend)]
mod cxx;
#[cfg(all(fairplay_backend, target_os = "linux", not(fairplay_images)))]
mod dns;
#[cfg(fairplay_backend)]
mod fps;
#[cfg(fairplay_backend)]
mod mp4;
#[cfg(fairplay_backend)]
mod stage;
#[cfg(fairplay_backend)]
mod tls;

#[cfg(fairplay_backend)]
pub use backend::Engine;

#[cfg(not(fairplay_backend))]
pub enum Engine {}
#[cfg(fairplay_backend)]
pub use stage::stage;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub trait Prompt: Send + Sync + 'static {
    fn verification_code(&self, title: &str, message: &str) -> Option<String>;

    fn dialog(&self, title: &str, message: &str, buttons: &[String]) -> Option<usize>;
}

pub struct NoPrompt;

impl Prompt for NoPrompt {
    fn verification_code(&self, _: &str, _: &str) -> Option<String> {
        None
    }
    fn dialog(&self, _: &str, _: &str, _: &[String]) -> Option<usize> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tokens {
    pub storefront: String,
    pub music_token: String,
}

#[derive(Debug)]
pub enum Error {
    Unsupported(&'static str),

    Setup(String),

    Cancelled,

    Apple(String),

    Crashed(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unsupported(what) => write!(f, "Apple Music playback needs {what}"),
            Error::Setup(why) => write!(f, "Apple Music playback could not start: {why}"),
            Error::Cancelled => write!(f, "sign-in cancelled"),
            Error::Apple(why) => write!(f, "{why}"),
            Error::Crashed(what) => write!(f, "Apple's libraries failed while handling {what}"),
        }
    }
}

impl std::error::Error for Error {}

#[cfg_attr(not(fairplay_backend), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
pub struct Key {
    handle: usize,
    epoch: u32,
}

impl Key {
    #[cfg(fairplay_backend)]
    pub(crate) fn new(handle: usize, epoch: u32) -> Key {
        Key { handle, epoch }
    }
}

pub fn prepare(data_dir: &Path) -> Result<std::path::PathBuf, Error> {
    #[cfg(not(fairplay_backend))]
    {
        let _ = data_dir;
        Err(Error::Unsupported(
            "linux, android, ios or macos on a supported 64-bit chip",
        ))
    }
    #[cfg(fairplay_backend)]
    {
        stage::stage(data_dir).map_err(Error::Setup)
    }
}

pub fn open(fairplay_dir: &Path, prompt: Arc<dyn Prompt>) -> Result<Engine, Error> {
    #[cfg(not(fairplay_backend))]
    {
        let _ = (fairplay_dir, prompt);
        Err(Error::Unsupported(
            "linux, android, ios or macos on a supported 64-bit chip",
        ))
    }
    #[cfg(fairplay_backend)]
    {
        Engine::open(fairplay_dir, prompt)
    }
}

#[cfg(fairplay_backend)]
pub fn clear_init(init: &[u8]) -> Result<Vec<u8>, String> {
    fps::clear_init(init)
}

#[cfg(fairplay_backend)]
pub fn defragment(init_clear: &[u8], segments: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    fps::defragment(init_clear, segments)
}

#[cfg(fairplay_backend)]
pub fn rebuild_segment(segment: &[u8]) -> Result<Vec<u8>, String> {
    let (moof, samples) = fps::split_segment(segment)?;
    fps::rebuild_segment(moof, samples)
}

pub fn helper_main() {
    let dir = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("usage: vleer-fairplay <data dir> <command> [args]"),
    );
    match prepare(&dir) {
        Ok(dir) => println!("staged in {}", dir.display()),
        Err(error) => eprintln!("{error}"),
    }
}
