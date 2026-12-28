use parking_lot::RwLock;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use tracing::{debug, info};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusColor {
    Accent,
    Warning,
    Destructive,
}

#[derive(Clone)]
pub struct StatusEntry {
    pub text: String,
    pub ratio: Option<f32>,
    pub color: StatusColor,
    pub opens_settings: bool,
}

#[derive(Default)]
pub struct StatusReporter {
    entries: RwLock<BTreeMap<String, StatusEntry>>,
}

impl StatusReporter {
    pub fn set(&self, key: &str, text: impl Into<String>, ratio: Option<f32>, color: StatusColor) {
        self.insert(key, text, ratio, color, false);
    }

    pub fn set_settings_link(&self, key: &str, text: impl Into<String>, color: StatusColor) {
        self.insert(key, text, None, color, true);
    }

    fn insert(
        &self,
        key: &str,
        text: impl Into<String>,
        ratio: Option<f32>,
        color: StatusColor,
        opens_settings: bool,
    ) {
        let text = text.into();
        let previous = self.entries.write().insert(
            key.to_string(),
            StatusEntry {
                text: text.clone(),
                ratio,
                color,
                opens_settings,
            },
        );
        match previous {
            _ if text.is_empty() => {}
            None => info!("status {key} shown: {text}"),
            Some(prev) if prev.text != text => debug!("status {key} updated: {text}"),
            Some(_) => {}
        }
    }

    pub fn clear(&self, key: &str) {
        if let Some(prev) = self.entries.write().remove(key)
            && !prev.text.is_empty()
        {
            info!("status {key} cleared (last: {})", prev.text);
        }
    }

    pub fn get(&self, key: &str) -> Option<StatusEntry> {
        self.entries.read().get(key).cloned()
    }

    pub fn entries(&self) -> Vec<StatusEntry> {
        self.entries.read().values().cloned().collect()
    }
}

static STATUS: OnceLock<StatusReporter> = OnceLock::new();

pub fn status() -> &'static StatusReporter {
    STATUS.get_or_init(StatusReporter::default)
}
