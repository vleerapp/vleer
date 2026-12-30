#![cfg_attr(
    all(not(test), not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

use tracing_subscriber::EnvFilter;
use tracing_subscriber::prelude::__tracing_subscriber_SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

mod discord_rpc;
mod media_controls;
mod single_instance;
mod tray;
mod ui;
mod updater;

use vleer_core::{data, executor, media, services, status};

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn tune_allocator() {
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 4);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 * 1024);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 128 * 1024);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn tune_allocator() {}

#[cfg(target_os = "linux")]
fn name_audio_stream() {
    if std::env::var_os("PIPEWIRE_PROPS").is_none() {
        unsafe {
            std::env::set_var(
                "PIPEWIRE_PROPS",
                "{ application.name = Vleer application.icon-name = vleer node.name = Vleer node.description = Vleer media.name = Vleer }",
            );
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn name_audio_stream() {}

fn main() -> anyhow::Result<()> {
    name_audio_stream();
    tune_allocator();

    let data_dir = dirs::data_dir()
        .expect("couldn't get data directory")
        .join("vleer");

    std::fs::create_dir_all(&data_dir).ok();

    let log_path = data_dir.join("vleer.log");
    if let Ok(meta) = std::fs::metadata(&log_path)
        && meta.len() > 5 * 1024 * 1024
    {
        let _ = std::fs::rename(&log_path, data_dir.join("vleer.log.old"));
    }
    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;

    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            EnvFilter::new(
                "info,lofty=error,symphonia=error,pulseaudio=warn,pulseaudio::client::reactor=off,symphonia_core::formats::probe=off",
            )
        }))
        .with(tracing_subscriber::fmt::layer())
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::sync::Mutex::new(log_file))
                .with_ansi(false),
        )
        .init();

    let skip_single_instance = std::env::args().any(|arg| arg == "--skip-single-instance");

    let mut instance_guard = if skip_single_instance {
        None
    } else {
        match single_instance::try_acquire()? {
            single_instance::AcquireResult::Acquired(guard) => Some(guard),
            single_instance::AcquireResult::AlreadyRunning => {
                tracing::warn!("Another Vleer instance is already running. Exiting.");
                return Ok(());
            }
        }
    };

    tracing::info!("Starting application");

    let launches = instance_guard
        .as_mut()
        .and_then(single_instance::SingleInstanceGuard::take_launches);

    futures::executor::block_on(ui::app::run(launches))
}
