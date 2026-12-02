use crate::ui::assets::image_cache::vleer_cache;
use crate::ui::assets::{ImageRequest, cover_uri};
use crate::ui::components::scroller::{ShiftAnimator, SmoothScrollable, drive_shift};
use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::data::config::Config;
use crate::data::db::Database;
use crate::data::models::{Cuid, Origin, Song};
use crate::media::playback::Playback;
use crate::media::queue::Queue;
use crate::ui::components::button::Button;
use crate::ui::components::context_menu::{ContextMenu, QueueChanged, song_context_menu_items};
use crate::ui::components::div::{flex_col, flex_row};
use crate::ui::components::icons::{self, SourceStyle, icon, source_marker};
use crate::ui::components::scrollbar::{Scrollbar, ScrollbarAxis, ScrollbarHandle};
use crate::ui::components::song_table::display_source;
use crate::ui::variables::Variables;

const ANIMATION_FPS: f32 = 15.0;
const ROW_HEIGHT: f32 = 36.0;
const QUEUE_WIDTH: f32 = 300.0;
const ROW_PITCH: f32 = ROW_HEIGHT + 8.0;

#[derive(Clone)]
struct QueueDragPayload {
    from_index: usize,
    song: Song,
}

impl Render for QueueDragPayload {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let variables = *cx.global::<Variables>();
        let song = self.song.clone();

        let is_current = cx
            .global::<Queue>()
            .get_current_song_id()
            .map(|id| id == song.id)
            .unwrap_or(false);

        let cover = div()
            .bg(variables.border)
            .size_full()
            .child(
                img(format!(
                    "{}?size={}",
                    cover_uri(
                        song.image_id.as_deref(),
                        ImageRequest::Track(song.id.clone())
                    ),
                    ROW_HEIGHT as u32
                ))
                .size_full()
                .object_fit(ObjectFit::Cover),
            )
            .into_any_element();

        let drag_w = QUEUE_WIDTH - variables.padding_16 * 2.0;

        div()
            .font_family("Feature Mono")
            .text_size(px(14.0))
            .line_height(px(14.0))
            .image_cache(vleer_cache("queue-image-cache"))
            .child(
                flex_row()
                    .w(px(drag_w))
                    .bg(variables.element)
                    .gap(px(variables.padding_8))
                    .pr(px(variables.padding_8))
                    .shadow_md()
                    .child(
                        div()
                            .size(px(ROW_HEIGHT))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child(cover),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_x_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_weight(FontWeight(500.0))
                            .text_color(if is_current {
                                variables.text
                            } else {
                                variables.text_secondary
                            })
                            .child(song.title.clone()),
                    )
                    .child(div().flex_1()),
            )
    }
}

pub struct QueuePane {
    songs: Vec<Song>,
    drag_from: Option<usize>,
    drag_over: Option<usize>,
    is_animating: bool,
    scroll_handle: UniformListScrollHandle,
    last_current_song_id: Option<Cuid>,
    context_menu: Entity<ContextMenu>,
    shift: Entity<ShiftAnimator>,
}

impl QueuePane {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<QueueChanged>(|this, cx| {
            this.drag_from = None;
            this.drag_over = None;
            this.reload_songs(cx);
        })
        .detach();

        let shift = cx.new(|_| ShiftAnimator::default());
        cx.observe(&shift, |_, _, cx| cx.notify()).detach();

        let mut pane = Self {
            songs: Vec::new(),
            drag_from: None,
            drag_over: None,
            is_animating: false,
            scroll_handle: UniformListScrollHandle::default(),
            last_current_song_id: None,
            context_menu: cx.new(|_| ContextMenu::new()),
            shift,
        };
        pane.reload_songs(cx);
        pane
    }

    fn ensure_animation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_animating {
            return;
        }
        self.is_animating = true;
        cx.spawn_in(
            window,
            |view: WeakEntity<QueuePane>, cx: &mut AsyncWindowContext| {
                let mut cx = cx.clone();
                async move {
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs_f32(1.0 / ANIMATION_FPS))
                            .await;

                        let should_continue = view.update(&mut cx, |this, cx| {
                            let has_playing = this.songs.iter().any(|s| {
                                cx.global::<Queue>()
                                    .get_current_song_id()
                                    .map(|id| id == s.id)
                                    .unwrap_or(false)
                                    && cx.global::<Playback>().get_playing()
                            });
                            if has_playing {
                                cx.notify();
                                true
                            } else {
                                this.is_animating = false;
                                false
                            }
                        });

                        if should_continue.is_err() || !should_continue.unwrap() {
                            break;
                        }
                    }
                }
            },
        )
        .detach();
    }

    fn commit_drag(&mut self, cx: &mut Context<Self>) {
        let Some(from) = self.drag_from.take() else {
            return;
        };
        let to = self.drag_over.take().unwrap_or(from);
        cx.notify();
        if from != to {
            cx.update_global::<Queue, _>(|q, _| {
                q.move_song_display(from, to);
            });
            cx.set_global(QueueChanged);
        }
    }

    fn reload_songs(&mut self, cx: &mut Context<Self>) {
        let items: Vec<Cuid> = cx.global::<Queue>().get_items();
        let db = cx.global::<Database>().clone();
        let bg = cx.background_executor().clone();

        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let songs = bg
                .spawn(async move {
                    let fetched = db.get_songs_by_ids(&items).unwrap_or_default();
                    let id_to_song: std::collections::HashMap<_, _> =
                        fetched.into_iter().map(|s| (s.id.clone(), s)).collect();
                    items
                        .iter()
                        .filter_map(|id| id_to_song.get(id).cloned())
                        .collect::<Vec<Song>>()
                })
                .await;
            cx.update(|cx| {
                this.update(cx, |pane, cx| {
                    pane.songs = songs;
                    cx.notify();
                })
            })
            .ok();
        })
        .detach();
    }
}

struct RowState<'a> {
    display_idx: usize,
    slot_idx: usize,
    shift: f32,
    song: &'a Song,
    is_current: bool,
    spectrum: [f32; 4],
    visualizer_enabled: bool,
    origin: Origin,
}

fn render_row(
    view: &Entity<QueuePane>,
    state: RowState<'_>,
    variables: &Variables,
    context_menu: Entity<ContextMenu>,
) -> impl IntoElement {
    let RowState {
        display_idx,
        slot_idx,
        shift,
        song,
        is_current,
        spectrum,
        visualizer_enabled,
        origin,
    } = state;
    let song = song.clone();
    let variables = *variables;

    let cover = div()
        .bg(variables.border)
        .size_full()
        .child(
            img(format!(
                "{}?size={}",
                cover_uri(
                    song.image_id.as_deref(),
                    ImageRequest::Track(song.id.clone())
                ),
                ROW_HEIGHT as u32
            ))
            .size_full()
            .object_fit(ObjectFit::Cover),
        )
        .into_any_element();

    let drag_payload = QueueDragPayload {
        from_index: display_idx,
        song: song.clone(),
    };

    let drag_view = view.clone();
    let drop_view = view.clone();
    let song_id_for_ctx = song.id.clone();

    div()
        .px(px(variables.padding_16))
        .pb(px(variables.padding_8))
        .child(
            flex_row()
                .relative()
                .top(px(shift))
                .w_full()
                .items_center()
                .id(ElementId::Name(
                    format!("queue-item-{}", display_idx).into(),
                ))
                .group("queue-item")
                .bg(variables.element)
                .hover_style(|s| s.bg(variables.element_hover))
                .gap(px(variables.padding_8))
                .pr(px(variables.padding_8))
                .on_mouse_down(MouseButton::Right, move |event, _window, cx| {
                    let items = song_context_menu_items(song_id_for_ctx.clone(), cx);
                    context_menu.update(cx, |menu, cx| {
                        menu.show(event.position, items, cx);
                    });
                })
                .on_drag_move(move |e: &DragMoveEvent<QueueDragPayload>, _window, cx| {
                    let mut bounds = e.bounds;
                    bounds.origin.y -= px(shift);
                    if !bounds.contains(&e.event.position) {
                        return;
                    }
                    drag_view.update(cx, |this, cx| {
                        if this.drag_over != Some(slot_idx) {
                            this.drag_from = Some(e.drag(cx).from_index);
                            this.drag_over = Some(slot_idx);
                            cx.notify();
                        }
                    });
                })
                .on_drop(move |payload: &QueueDragPayload, _window, cx| {
                    finish_drop(&drop_view, payload.from_index, cx);
                })
                .on_drag(
                    drag_payload,
                    move |payload: &QueueDragPayload, _offset, _window, cx| {
                        cx.new(|_| payload.clone())
                    },
                )
                .cursor_move()
                .child(
                    div()
                        .size(px(ROW_HEIGHT))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .relative()
                        .group("cover-container")
                        .child(cover)
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, move |_event, _window, cx| {
                            cx.stop_propagation();
                            cx.update_global::<Queue, _>(|q, cx| {
                                q.set_current_index_display(display_idx, cx);
                            });
                            cx.update_global::<Playback, _>(|p, cx| {
                                p.play_queue(cx);
                            });
                            cx.set_global(QueueChanged);
                        })
                        .child(
                            flex_row()
                                .absolute()
                                .inset_0()
                                .gap(px(3.0))
                                .p(px(5.0))
                                .bg(black().opacity(0.5))
                                .when(!is_current || !visualizer_enabled, |s| s.invisible())
                                .group_hover_style("cover-container", |s| s.invisible())
                                .children((0..4).map(move |i| {
                                    let height_pct = (spectrum[i] * 100.0).clamp(10.0, 80.0);
                                    let height_px = ROW_HEIGHT * (height_pct / 100.0);
                                    div().w(px(4.0)).h(px(height_px)).bg(variables.text)
                                })),
                        )
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(black().opacity(0.5))
                                .invisible()
                                .group_hover_style("cover-container", |s| s.visible())
                                .child(icon(icons::PLAY).size(px(16.0)).text_color(variables.text)),
                        ),
                )
                .child(
                    flex_row()
                        .flex_1()
                        .min_w_0()
                        .id(ElementId::Name(
                            format!("queue-item-drag-{}", display_idx).into(),
                        ))
                        .items_center()
                        .child(
                            div()
                                .min_w_0()
                                .overflow_x_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_weight(FontWeight(500.0))
                                .text_color(if is_current {
                                    variables.text
                                } else {
                                    variables.text_secondary
                                })
                                .child(song.title.clone()),
                        )
                        .child(div().flex_1()),
                )
                .child(source_marker(
                    format!("queue-item-{display_idx}-source"),
                    &origin,
                    &variables,
                    SourceStyle::IconOnly,
                ))
                .child(
                    div()
                        .invisible()
                        .group_hover_style("queue-item", |s| s.visible())
                        .flex_shrink_0()
                        .child(
                            Button::new(format!("queue-remove-{display_idx}"))
                                .icon(icons::X)
                                .hover_style(|s| s.bg(variables.element_hover))
                                .on_mouse_down(MouseButton::Left, move |_event, _window, cx| {
                                    cx.update_global::<Queue, _>(|q, _| {
                                        q.remove_at_display(display_idx);
                                    });
                                    cx.set_global(QueueChanged);
                                }),
                        ),
                ),
        )
}

fn render_drop_slot(
    view: &Entity<QueuePane>,
    display_idx: usize,
    variables: &Variables,
) -> impl IntoElement {
    let slot_view = view.clone();
    let drop_view = view.clone();
    let variables = *variables;

    div()
        .id(ElementId::Name(
            format!("queue-slot-{}", display_idx).into(),
        ))
        .px(px(variables.padding_16))
        .pb(px(variables.padding_8))
        .child(div().w_full().h(px(ROW_HEIGHT)))
        .on_drag_move(move |e: &DragMoveEvent<QueueDragPayload>, _window, cx| {
            if !e.bounds.contains(&e.event.position) {
                return;
            }
            slot_view.update(cx, |this, cx| {
                if this.drag_over != Some(display_idx) {
                    this.drag_from = Some(e.drag(cx).from_index);
                    this.drag_over = Some(display_idx);
                    cx.notify();
                }
            });
        })
        .on_drop(move |payload: &QueueDragPayload, _window, cx| {
            finish_drop(&drop_view, payload.from_index, cx);
        })
}

fn finish_drop(view: &Entity<QueuePane>, from: usize, cx: &mut App) {
    view.update(cx, |this, cx| {
        let to = this.drag_over.unwrap_or(from);
        this.drag_from = None;
        this.drag_over = None;
        if from != to {
            cx.update_global::<Queue, _>(|q, _| {
                q.move_song_display(from, to);
            });
            cx.set_global(QueueChanged);
        } else {
            cx.notify();
        }
    });
}

impl Render for QueuePane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let variables = *cx.global::<Variables>();
        let is_empty = self.songs.is_empty();

        let current_song_id = cx.global::<Queue>().get_current_song_id();

        if current_song_id != self.last_current_song_id {
            self.last_current_song_id = current_song_id.clone();
            if let Some(display_idx) = cx.global::<Queue>().get_current_display_index()
                && display_idx < self.songs.len()
            {
                self.scroll_handle
                    .scroll_to_item_strict(display_idx, ScrollStrategy::Top);
            }
        }

        let is_globally_playing = cx.global::<Playback>().get_playing();
        let visualizer_enabled = cx.global::<Config>().get().appearance.visualizer;
        let spectrum = if is_globally_playing && visualizer_enabled {
            cx.global::<Playback>().get_spectrum()
        } else {
            [0.1, 0.1, 0.1, 0.1]
        };

        let any_playing = self.songs.iter().any(|s| {
            current_song_id
                .as_ref()
                .map(|id| id == &s.id)
                .unwrap_or(false)
                && is_globally_playing
        });
        if any_playing {
            self.ensure_animation(window, cx);
        }

        let drag_from = self.drag_from;
        let drag_over = self.drag_over;
        let songs = self.songs.clone();
        let row_count = songs.len();
        let view_handle = cx.entity();
        let context_menu = self.context_menu.clone();
        let shift = self.shift.clone();

        let drag = match drag_from {
            Some(from) if from < row_count => {
                Some((from, drag_over.unwrap_or(from).min(row_count - 1)))
            }
            _ => None,
        };

        let reset_view = cx.entity();
        let reset_view_out = cx.entity();

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                reset_view.update(cx, |this: &mut QueuePane, cx| {
                    this.commit_drag(cx);
                });
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                reset_view_out.update(cx, |this: &mut QueuePane, cx| {
                    this.commit_drag(cx);
                });
            })
            .when(is_empty, |this| {
                this.child(
                    flex_col()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .p(px(variables.padding_16))
                        .text_color(variables.text_secondary)
                        .child("Queue is empty"),
                )
            })
            .when(!is_empty, |this| {
                let scroll_handle = self.scroll_handle.clone();
                let container_view = view_handle.clone();
                let container_scroll_handle = self.scroll_handle.clone();
                let padding_top: f32 = variables.padding_16;
                this.child(
                    div()
                        .size_full()
                        .min_h_0()
                        .relative()
                        .image_cache(vleer_cache("queue-image-cache"))
                        .on_drag_move(move |e: &DragMoveEvent<QueueDragPayload>, _window, cx| {
                            if row_count == 0 {
                                return;
                            }
                            let scroll_offset = container_scroll_handle.offset();
                            let rel_y = e.event.position.y
                                - e.bounds.top()
                                - scroll_offset.y
                                - px(padding_top);
                            let ratio: f32 = rel_y / px(ROW_PITCH);
                            let idx = ratio.floor().clamp(0.0, (row_count - 1) as f32) as usize;
                            let from = e.drag(cx).from_index;
                            container_view.update(cx, |this, cx| {
                                if this.drag_over != Some(idx) || this.drag_from != Some(from) {
                                    this.drag_from = Some(from);
                                    this.drag_over = Some(idx);
                                    cx.notify();
                                }
                            });
                        })
                        .child(
                            div().size_full().child(
                                uniform_list(
                                    ElementId::Name("queue-list".into()),
                                    row_count,
                                    move |range, window, cx| {
                                        if drag.is_none() {
                                            shift.update(cx, |shift, _| shift.clear());
                                        }
                                        let items = range
                                            .map(|display_idx| {
                                                let source = match drag {
                                                    Some((from, over)) => {
                                                        display_source(display_idx, from, over)
                                                    }
                                                    None => Some(display_idx),
                                                };

                                                let Some(source) = source else {
                                                    return render_drop_slot(
                                                        &view_handle,
                                                        display_idx,
                                                        &variables,
                                                    )
                                                    .into_any_element();
                                                };

                                                let shift_offset = shift.update(cx, |shift, _| {
                                                    shift.offset(
                                                        source,
                                                        display_idx as f32 * ROW_PITCH,
                                                    )
                                                });
                                                let song = &songs[source];
                                                let is_current = current_song_id
                                                    .as_ref()
                                                    .map(|id| id == &song.id)
                                                    .unwrap_or(false);

                                                render_row(
                                                    &view_handle,
                                                    RowState {
                                                        display_idx: source,
                                                        slot_idx: display_idx,
                                                        shift: shift_offset,
                                                        song,
                                                        is_current,
                                                        spectrum,
                                                        visualizer_enabled,
                                                        origin: cx
                                                            .global::<Database>()
                                                            .song_origin(&song.id),
                                                    },
                                                    &variables,
                                                    context_menu.clone(),
                                                )
                                                .into_any_element()
                                            })
                                            .collect::<Vec<_>>();
                                        drive_shift(&shift, window, cx);
                                        items
                                    },
                                )
                                .track_scroll(&scroll_handle)
                                .size_full()
                                .pt(px(variables.padding_16))
                                .pb(px(variables.padding_16 - variables.padding_8)),
                            ),
                        )
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .right_0()
                                .bottom_0()
                                .left_0()
                                .child(
                                    Scrollbar::new(&self.scroll_handle)
                                        .axis(ScrollbarAxis::Vertical),
                                ),
                        )
                        .child(div().absolute().size_0().child(self.context_menu.clone()))
                        .smooth_scroll(&self.scroll_handle),
                )
            })
    }
}
