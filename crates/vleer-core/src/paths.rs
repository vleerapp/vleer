use std::path::PathBuf;
use std::sync::OnceLock;

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
static CACHE_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn set_data_dir(dir: PathBuf) {
    DATA_DIR.set(dir).ok();
}

pub fn set_cache_dir(dir: PathBuf) {
    CACHE_DIR.set(dir).ok();
}

pub fn data_dir() -> PathBuf {
    DATA_DIR.get().cloned().unwrap_or_else(|| {
        dirs::data_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("vleer")
    })
}

pub fn cache_dir() -> Option<PathBuf> {
    CACHE_DIR
        .get()
        .cloned()
        .or_else(|| dirs::cache_dir().map(|dir| dir.join("vleer")))
}
