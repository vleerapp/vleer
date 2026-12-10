use crate::executor::Executor;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use tracing::{debug, error, info};
use ureq::Agent;
use uuid::Uuid;

use crate::data::{config::Config, db::Database};

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum Os {
    Windows,
    #[serde(rename = "macOS")]
    MacOS,
    Linux,
    #[serde(rename = "iOS")]
    Ios,
    Android,
    Unknown,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct TelemetrySubmission {
    pub user_id: Uuid,
    pub app_version: String,
    pub os: Os,
    pub song_count: i64,
}

#[derive(Clone)]
pub struct Telemetry {
    agent: Agent,
    data_dir: PathBuf,
    executor: Executor,
}

gpui_global!(Telemetry);

impl Telemetry {
    pub fn is_first_launch(data_dir: &Path) -> bool {
        Self::migrate_id_file(data_dir);
        !data_dir.join("telemetry_id.txt").exists()
    }

    fn migrate_id_file(data_dir: &Path) {
        let old = data_dir.join("user_id.txt");
        let new = data_dir.join("telemetry_id.txt");
        if old.exists() && !new.exists() {
            let _ = fs::rename(&old, &new);
        }
    }

    pub fn new(executor: Executor, data_dir: PathBuf) -> Self {
        let agent: Agent = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(2)))
            .build()
            .into();

        let telemetry = Self {
            agent,
            data_dir,
            executor,
        };
        let _ = telemetry.get_or_create_user_id();
        telemetry
    }

    fn id_path(&self) -> PathBuf {
        self.data_dir.join("telemetry_id.txt")
    }

    pub fn version_changed(&self) -> bool {
        fs::read_to_string(self.id_path())
            .ok()
            .and_then(|s| {
                s.lines()
                    .nth(1)
                    .map(|v| v.trim() != env!("CARGO_PKG_VERSION"))
            })
            .unwrap_or(true)
    }

    pub fn submit(&self, db: &Database, config: &Config) {
        if !config.get().privacy.telemetry {
            debug!("Telemetry disabled in settings, skipping submission.");
            return;
        }

        let url = if cfg!(debug_assertions) {
            "http://localhost:3000/telemetry/v1"
        } else {
            "https://api.vleer.app/telemetry/v1"
        };

        let user_id = match self.get_or_create_user_id() {
            Ok(id) => id,
            Err(e) => {
                error!("Telemetry failed to get user_id: {e}");
                return;
            }
        };

        let payload = TelemetrySubmission {
            user_id,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            os: self.current_os(),
            song_count: db.count_songs(None).unwrap_or(0),
        };

        let agent = self.agent.clone();
        let id_path = self.id_path();
        self.executor
            .spawn(async move {
                match agent.post(url).send_json(&payload) {
                    Ok(res) if res.status().is_success() => {
                        info!("Telemetry sent, payload: {payload:?}");
                        let identity = format!("{}\n{}", payload.user_id, payload.app_version);
                        if let Err(e) = fs::write(&id_path, identity) {
                            error!("Telemetry failed to store sent version: {e}");
                        }
                    }
                    Ok(res) => error!("Telemetry status: {}, payload: {payload:?}", res.status()),
                    Err(e) if cfg!(debug_assertions) => {
                        debug!("Telemetry error (debug build): {e}, payload: {payload:?}")
                    }
                    Err(e) => error!("Telemetry error: {e}, payload: {payload:?}"),
                }
            })
            .detach();
    }

    fn current_os(&self) -> Os {
        match std::env::consts::OS {
            "windows" => Os::Windows,
            "macos" => Os::MacOS,
            "linux" => Os::Linux,
            "ios" => Os::Ios,
            "android" => Os::Android,
            _ => Os::Unknown,
        }
    }

    fn get_or_create_user_id(&self) -> Result<Uuid> {
        let path = self.id_path();
        if let Ok(s) = fs::read_to_string(&path)
            && let Some(line) = s.lines().next()
            && let Ok(id) = Uuid::parse_str(line.trim())
        {
            return Ok(id);
        }

        let id = Uuid::new_v4();
        if !self.data_dir.exists() {
            fs::create_dir_all(&self.data_dir)?;
        }
        fs::write(&path, id.to_string())?;
        Ok(id)
    }
}
