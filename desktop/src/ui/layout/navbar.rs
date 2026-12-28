use gpui::prelude::FluentBuilder;
use gpui::*;
use std::time::Duration;

pub use crate::status::status;

use crate::ui::{
    app::MainWindow,
    components::{
        div::flex_row,
        icons::{HOME, SEARCH, SETTINGS},
        nav_button::NavButton,
        titlebar::{history_buttons, history_in_titlebar},
    },
    variables::Variables,
    views::AppView,
};
use crate::updater::Updater;

pub struct Navbar {
    _refresh_task: Task<()>,
}

pub struct NavbarProgressBar {
    _refresh_task: Task<()>,
}

fn spawn_refresh<T: 'static>(cx: &mut Context<T>) -> Task<()> {
    cx.spawn(async move |this, cx: &mut AsyncApp| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            if cx
                .update(|cx| {
                    this.update(cx, |_this, cx| {
                        cx.notify();
                    })
                })
                .is_err()
            {
                break;
            }
        }
    })
}

impl Navbar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            _refresh_task: spawn_refresh(cx),
        }
    }
}

impl NavbarProgressBar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            _refresh_task: spawn_refresh(cx),
        }
    }
}

impl Render for Navbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let variables = cx.global::<Variables>();
        let entries = status().entries();
        let show_history = !history_in_titlebar(window);
        let update = cx.try_global::<Updater>().and_then(|u| u.available());

        flex_row()
            .h_full()
            .justify_between()
            .child(
                flex_row()
                    .p(px(variables.padding_16))
                    .gap(px(variables.padding_16))
                    .child(NavButton::new(HOME, Some("Home"), None, AppView::Home))
                    .child(NavButton::new(
                        SEARCH,
                        Some("Search"),
                        None,
                        AppView::CatalogSearch,
                    ))
                    .when(show_history, |this| this.child(history_buttons(cx))),
            )
            .child({
                let mut row = flex_row().items_center().gap(px(variables.padding_16));
                if let Some(info) = update {
                    row = row.child(
                        div()
                            .id("update-notice")
                            .cursor_pointer()
                            .text_color(variables.accent)
                            .font_weight(FontWeight(500.0))
                            .child(format!(
                                "v{} is available →",
                                info.version.trim_start_matches('v')
                            ))
                            .on_mouse_down(MouseButton::Left, |_event, window, cx| {
                                if let Some(Some(root)) = window.root::<MainWindow>() {
                                    root.update(cx, |view, cx| {
                                        view.set_current_view(AppView::Settings, window, cx);
                                    });
                                }
                            }),
                    );
                }
                for entry in entries.into_iter().filter(|entry| !entry.text.is_empty()) {
                    let color = match entry.color {
                        crate::status::StatusColor::Accent => variables.accent,
                        crate::status::StatusColor::Warning => variables.warning,
                        crate::status::StatusColor::Destructive => variables.destructive,
                    };
                    let opens_settings = entry.opens_settings;
                    row = row.child(
                        div()
                            .id(SharedString::from(format!("status-{}", entry.text)))
                            .text_color(color)
                            .font_weight(FontWeight(500.0))
                            .when(opens_settings, |this| {
                                this.cursor_pointer().on_mouse_down(
                                    MouseButton::Left,
                                    |_event, window, cx| {
                                        if let Some(Some(root)) = window.root::<MainWindow>() {
                                            root.update(cx, |view, cx| {
                                                view.open_general_settings(window, cx);
                                            });
                                        }
                                    },
                                )
                            })
                            .child(entry.text),
                    );
                }
                row.child(div().p(px(variables.padding_16)).child(NavButton::new(
                    SETTINGS,
                    Some("Settings"),
                    None,
                    AppView::Settings,
                )))
            })
    }
}

impl Render for NavbarProgressBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let variables = cx.global::<Variables>();
        let entries = status().entries();
        let bar_color = entries
            .iter()
            .filter_map(|e| e.ratio.map(|r| (r, e.color)))
            .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(_, c)| c)
            .unwrap_or(crate::status::StatusColor::Accent);
        let ratio = entries
            .iter()
            .filter_map(|e| e.ratio)
            .fold(0.0_f32, f32::max);

        let bg = match bar_color {
            crate::status::StatusColor::Accent => variables.accent,
            crate::status::StatusColor::Warning => variables.warning,
            crate::status::StatusColor::Destructive => variables.destructive,
        };

        div()
            .absolute()
            .left_0()
            .bottom_0()
            .h(px(2.0))
            .when(ratio > 0.0, |this| this.w(relative(ratio)).bg(bg))
    }
}
