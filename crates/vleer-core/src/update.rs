use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    Stable,
    Nightly,
}

impl UpdateChannel {
    pub fn of_running_build() -> Self {
        if env!("CARGO_PKG_VERSION").contains("-nightly") {
            Self::Nightly
        } else {
            Self::Stable
        }
    }

    pub fn is_nightly(self) -> bool {
        matches!(self, Self::Nightly)
    }
}

pub fn download_progress(current: u64, total: u64) -> (String, Option<f32>) {
    let mb = |b: u64| b as f64 / 1_048_576.0;
    if total == 0 {
        return (format!("Downloading: {:.1} MB", mb(current)), None);
    }
    let ratio = (current as f32 / total as f32).clamp(0.0, 1.0);
    (
        format!(
            "Downloading: {:.1}/{:.1} MB - {:.0}%",
            mb(current),
            mb(total),
            ratio * 100.0
        ),
        Some(ratio),
    )
}
