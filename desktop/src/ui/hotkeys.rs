use crate::ui::components::context_menu::{LibraryDataChanged, ServersChanged};
use gpui::{
    Action, App, BorrowAppContext, Context, KeyBinding, KeyBindingContextPredicate, Window, actions,
};
use tracing::{debug, error, info};

use crate::{
    data::{config::Config, db::Database, scanner::Scanner},
    media::{playback::Playback, queue::Queue},
    ui::{app::MainWindow, views::AppView},
    updater::{Updater, run_check_in_background},
};

actions!(
    vleer,
    [Quit, ReloadConfig, Scan, ForceScan, CheckForUpdates]
);
actions!(navigation, [GoBack, GoForward, OpenSettings, FocusSearch]);
actions!(
    player,
    [PlayPause, Next, Previous, SeekForward, SeekBackward]
);

pub fn binding(keys: &str, action: impl Action, context: Option<&str>, cx: &App) -> KeyBinding {
    let context = context.map(|context| KeyBindingContextPredicate::parse(context).unwrap().into());
    KeyBinding::load(keys, Box::new(action), context, false, None, cx).unwrap()
}

pub fn register_actions(cx: &mut App) {
    cx.on_action(quit);
    cx.on_action(reload_config);
    cx.on_action(scan);
    cx.on_action(force_scan);
    cx.on_action(check_for_updates);

    cx.on_action(go_back);
    cx.on_action(go_forward);
    cx.on_action(open_settings);
    cx.on_action(focus_search);
    cx.on_action(play_pause);
    cx.on_action(next);
    cx.on_action(previous);
    cx.on_action(seek_forward);
    cx.on_action(seek_backward);

    cx.bind_keys([binding("secondary-alt-r", ReloadConfig, None, cx)]);
    cx.bind_keys([binding("secondary-w", Quit, None, cx)]);
    cx.bind_keys([binding("secondary-q", Quit, None, cx)]);
    cx.bind_keys([binding("secondary-r", Scan, None, cx)]);
    cx.bind_keys([binding("secondary-shift-r", ForceScan, None, cx)]);
    cx.bind_keys([binding("secondary-u", CheckForUpdates, None, cx)]);

    cx.bind_keys([binding("right", SeekForward, None, cx)]);
    cx.bind_keys([binding("left", SeekBackward, None, cx)]);

    let (previous_key, next_key) = if cfg!(target_os = "macos") {
        ("secondary-alt-left", "secondary-alt-right")
    } else {
        ("ctrl-left", "ctrl-right")
    };
    cx.bind_keys([binding(next_key, Next, None, cx)]);
    cx.bind_keys([binding(previous_key, Previous, None, cx)]);

    let (back_key, forward_key) = if cfg!(target_os = "macos") {
        ("cmd-left", "cmd-right")
    } else {
        ("alt-left", "alt-right")
    };
    cx.bind_keys([binding(back_key, GoBack, None, cx)]);
    cx.bind_keys([binding(forward_key, GoForward, None, cx)]);
    cx.bind_keys([binding("secondary-,", OpenSettings, None, cx)]);
    cx.bind_keys([binding("secondary-f", FocusSearch, None, cx)]);
    cx.bind_keys([binding("space", PlayPause, None, cx)]);

    debug!("Actions: {:?}", cx.all_action_names());
}

pub fn quit(_: &Quit, cx: &mut App) {
    info!("Quitting...");

    cx.update_global::<Config, _>(|config, _| {
        if let Err(e) = config.save() {
            error!("Failed to save config: {}", e);
        }
    });

    cx.quit();
}

fn navigate(cx: &mut App, f: fn(&mut MainWindow, &mut Window, &mut Context<MainWindow>)) {
    let Some(handle) = cx.active_window() else {
        return;
    };
    cx.defer(move |cx| {
        handle
            .update(cx, |_, window, cx| {
                if let Some(Some(root)) = window.root::<MainWindow>() {
                    root.update(cx, |view, cx| f(view, window, cx));
                }
            })
            .ok();
    });
}

fn go_back(_: &GoBack, cx: &mut App) {
    debug!("GoBack");
    navigate(cx, MainWindow::go_back);
}

fn go_forward(_: &GoForward, cx: &mut App) {
    debug!("GoForward");
    navigate(cx, MainWindow::go_forward);
}

fn open_settings(_: &OpenSettings, cx: &mut App) {
    navigate(cx, |view, window, cx| {
        view.set_current_view(AppView::Settings, window, cx)
    });
}

fn focus_search(_: &FocusSearch, cx: &mut App) {
    navigate(cx, MainWindow::focus_search);
}

fn play_pause(_: &PlayPause, cx: &mut App) {
    cx.update_global::<Playback, _>(|playback, _cx| {
        playback.play_pause();
    });
}

fn previous(_: &Previous, cx: &mut App) {
    cx.update_global::<Playback, _>(|playback, _cx| {
        playback.previous();
    });
}

const SEEK_STEP_SECS: f32 = 10.0;

fn seek_by(cx: &mut App, delta: f32) {
    let duration = cx
        .global::<Queue>()
        .get_current_song()
        .map(|song| song.duration as f32 / 1000.0);
    cx.update_global::<Playback, _>(|playback, _cx| {
        let mut target = (playback.get_position() + delta).max(0.0);
        if let Some(duration) = duration {
            target = target.min(duration);
        }
        if let Err(e) = playback.seek(target) {
            error!("Seek failed: {}", e);
        }
    });
}

fn seek_forward(_: &SeekForward, cx: &mut App) {
    seek_by(cx, SEEK_STEP_SECS);
}

fn seek_backward(_: &SeekBackward, cx: &mut App) {
    seek_by(cx, -SEEK_STEP_SECS);
}

fn next(_: &Next, cx: &mut App) {
    cx.update_global::<Playback, _>(|playback, _cx| {
        playback.next();
    });
}

fn reload_config(_: &ReloadConfig, cx: &mut App) {
    cx.update_global::<Config, _>(|config, _cx| {
        if let Err(e) = config.reload() {
            error!("Failed to reload config: {}", e);
        }
    });

    crate::ui::core_glue::load_server_config(cx);
    cx.set_global(ServersChanged);
    cx.set_global(LibraryDataChanged);

    let config = cx.global::<Config>().clone();
    let (eq_enabled, gains, q_values) = {
        let eq = &config.get().playback.equalizer;
        (eq.enabled, eq.gains.clone(), eq.q_values.clone())
    };
    cx.update_global::<Playback, _>(|playback, _cx| {
        playback.apply_config(&config);
        if eq_enabled {
            playback.apply_eq_settings(&gains, &q_values);
        } else {
            playback.set_eq_enabled(false);
        }
    });

    use crate::status::StatusColor;
    let warning = cx.global::<Config>().parse_warning();
    if let Some(warning) = warning {
        crate::ui::layout::navbar::status().set(
            "config.parse_error",
            warning,
            None,
            StatusColor::Destructive,
        );
    } else {
        crate::ui::layout::navbar::status().clear("config.parse_error");
    }

    let db = cx.global::<Database>().clone();
    let scanner = cx.global::<Scanner>().clone();

    cx.spawn(async move |_cx| match scanner.scan(&db).await {
        Ok(_) => {}
        Err(e) => {
            error!("Scan after config reload failed: {}", e);
        }
    })
    .detach();
}

fn scan(_: &Scan, cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let scanner = cx.global::<Scanner>().clone();

    cx.spawn(async move |_cx| match scanner.scan(&db).await {
        Ok(_) => {}
        Err(e) => {
            error!("Manual scan failed: {}", e);
        }
    })
    .detach();
}

fn check_for_updates(_: &CheckForUpdates, cx: &mut App) {
    let updater = cx.global::<Updater>().clone();
    let channel = cx.global::<Config>().get().updates.channel;
    run_check_in_background(updater, channel, cx.background_executor());
}

fn force_scan(_: &ForceScan, cx: &mut App) {
    let db = cx.global::<Database>().clone();
    let scanner = cx.global::<Scanner>().clone();

    cx.spawn(async move |_cx| match scanner.force_scan(&db).await {
        Ok(_) => {}
        Err(e) => {
            error!("Manual Full scan failed: {}", e);
        }
    })
    .detach();
}
