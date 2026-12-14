use vleer_core::data::config::{FftSize, QualitySetting};
use vleer_core::status::{StatusColor, status};

use crate::core::{Result, VleerCore};

#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct AppearanceInfo {
    pub visualizer: bool,
    pub spectrum: bool,
    pub peak_caps: bool,
    pub emphasize_beats: bool,
    pub fft_size: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FftOption {
    pub size: u32,
    pub label: String,
}

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum QualityKind {
    Stream,
    Download,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct QualityInfo {
    pub format: String,
    pub bitrate: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct IntegrationsInfo {
    pub lastfm_configured: bool,
    pub lastfm_connected: bool,
    pub lastfm_username: Option<String>,
    pub listenbrainz_url: String,
    pub listenbrainz_connected: bool,
    pub listenbrainz_username: Option<String>,
    pub scrobble_threshold: f32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LastfmAuthorization {
    pub token: String,
    pub url: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct StatusMessage {
    pub text: String,
    pub ratio: Option<f32>,
    pub warning: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AboutInfo {
    pub version: String,
    pub description: String,
    pub license: String,
    pub repository: String,
    pub website: String,
}

#[uniffi::export]
pub fn about_info() -> AboutInfo {
    AboutInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        description: include_str!("../../../desktop/Cargo.toml")
            .lines()
            .find_map(|line| line.strip_prefix("description = "))
            .unwrap_or_default()
            .trim_matches('"')
            .to_string(),
        license: env!("CARGO_PKG_LICENSE").to_string(),
        repository: env!("CARGO_PKG_REPOSITORY").to_string(),
        website: env!("CARGO_PKG_HOMEPAGE").to_string(),
    }
}

#[uniffi::export]
impl VleerCore {
    pub fn appearance(&self) -> AppearanceInfo {
        let settings = self.config.get();
        let appearance = &settings.appearance;
        AppearanceInfo {
            visualizer: appearance.visualizer,
            spectrum: appearance.spectrum.enabled,
            peak_caps: appearance.spectrum.peak_caps,
            emphasize_beats: appearance.spectrum.emphasize_beats,
            fft_size: appearance.spectrum.fft_size.into(),
        }
    }

    pub fn set_appearance(&self, appearance: AppearanceInfo) {
        self.config.set(|settings| {
            settings.appearance.visualizer = appearance.visualizer;
            let spectrum = &mut settings.appearance.spectrum;
            spectrum.enabled = appearance.spectrum;
            spectrum.peak_caps = appearance.peak_caps;
            spectrum.emphasize_beats = appearance.emphasize_beats;
            spectrum.fft_size = FftSize::from(appearance.fft_size);
        });
    }

    pub fn fft_options(&self) -> Vec<FftOption> {
        FftSize::ALL
            .into_iter()
            .map(|size| FftOption {
                size: size.into(),
                label: size.label().to_string(),
            })
            .collect()
    }

    pub fn quality(&self, kind: QualityKind) -> QualityInfo {
        let settings = self.config.get();
        let setting = match kind {
            QualityKind::Stream => &settings.servers.stream,
            QualityKind::Download => &settings.servers.download,
        };
        QualityInfo {
            format: if setting.is_original() {
                "original".to_string()
            } else {
                setting.format.clone()
            },
            bitrate: setting.bitrate,
        }
    }

    pub fn set_quality(&self, kind: QualityKind, quality: QualityInfo) {
        self.config.set(|settings| {
            let setting = match kind {
                QualityKind::Stream => &mut settings.servers.stream,
                QualityKind::Download => &mut settings.servers.download,
            };
            setting.format = quality.format;
            setting.bitrate = quality.bitrate;
        });
    }

    pub fn quality_formats(&self) -> Vec<String> {
        QualitySetting::FORMATS.map(str::to_string).to_vec()
    }

    pub fn quality_bitrates(&self) -> Vec<u32> {
        QualitySetting::BITRATES.to_vec()
    }

    pub fn telemetry_enabled(&self) -> bool {
        self.config.get().privacy.telemetry
    }

    pub fn set_telemetry_enabled(&self, enabled: bool) {
        self.config
            .set(|settings| settings.privacy.telemetry = enabled);
    }

    pub fn integrations(&self) -> IntegrationsInfo {
        let settings = self.config.get();
        let lastfm = &settings.integrations.lastfm;
        let listenbrainz = &settings.integrations.listenbrainz;
        IntegrationsInfo {
            lastfm_configured: vleer_core::services::lastfm::LastfmClient::is_configured(),
            lastfm_connected: lastfm.session_key.is_some(),
            lastfm_username: lastfm.username.clone(),
            listenbrainz_url: listenbrainz.url.clone(),
            listenbrainz_connected: listenbrainz.token.is_some(),
            listenbrainz_username: listenbrainz.username.clone(),
            scrobble_threshold: lastfm.scrobble_threshold,
        }
    }

    pub fn set_scrobble_threshold(&self, threshold: f32) {
        self.config.set(|settings| {
            settings.integrations.lastfm.scrobble_threshold = threshold;
        });
    }

    pub fn lastfm_authorize(&self) -> Result<LastfmAuthorization> {
        let token = self.lastfm.request_token()?;
        let url = vleer_core::services::lastfm::LastfmClient::auth_url(&token);
        Ok(LastfmAuthorization { token, url })
    }

    pub fn lastfm_complete(&self, token: String) -> bool {
        let Ok((session_key, username)) = self.lastfm.get_session(&token) else {
            return false;
        };
        self.config.set(|settings| {
            settings.integrations.lastfm.session_key = Some(session_key);
            settings.integrations.lastfm.username = Some(username);
        });
        true
    }

    pub fn lastfm_logout(&self) {
        self.config.set(|settings| {
            settings.integrations.lastfm.session_key = None;
            settings.integrations.lastfm.username = None;
        });
    }

    pub fn set_listenbrainz_url(&self, url: String) {
        self.config.set(|settings| {
            settings.integrations.listenbrainz.url = url.trim().to_string();
        });
    }

    pub fn listenbrainz_connect(&self, token: String) -> Result<()> {
        let token = token.trim().to_string();
        let url = self.config.get().integrations.listenbrainz.url.clone();
        let username = self.listenbrainz.validate_token(&url, &token)?;
        self.config.set(|settings| {
            settings.integrations.listenbrainz.token = Some(token);
            settings.integrations.listenbrainz.username = Some(username);
        });
        Ok(())
    }

    pub fn listenbrainz_logout(&self) {
        self.config.set(|settings| {
            settings.integrations.listenbrainz.token = None;
            settings.integrations.listenbrainz.username = None;
        });
    }

    pub fn status_messages(&self) -> Vec<StatusMessage> {
        status()
            .entries()
            .into_iter()
            .map(|entry| StatusMessage {
                text: entry.text,
                ratio: entry.ratio,
                warning: entry.color != StatusColor::Accent,
            })
            .collect()
    }
}
