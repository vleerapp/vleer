use gpui::{prelude::FluentBuilder as _, *};
use std::rc::Rc;

use crate::ui::{
    components::{
        div::{flex_col, flex_row},
        icons::{self, icon},
    },
    variables::Variables,
};

const HEIGHT: f32 = 32.0;
const MENU_OFFSET: f32 = 4.0;

type OnChangeHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Select {
    id: SharedString,
    label: SharedString,
    options: Vec<SharedString>,
    selected: Option<usize>,
    width: f32,
    on_change: Option<OnChangeHandler>,
}

impl Select {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            options: Vec::new(),
            selected: None,
            width: 128.0,
            on_change: None,
        }
    }

    pub fn options(mut self, options: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
        self.options = options.into_iter().map(Into::into).collect();
        self
    }

    pub fn selected(mut self, selected: Option<usize>) -> Self {
        self.selected = selected;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

struct SelectState {
    open: bool,
    highlighted: usize,
    focus: FocusHandle,
}

fn update(state: &Entity<SelectState>, cx: &mut App, change: impl FnOnce(&mut SelectState)) {
    state.update(cx, |state, cx| {
        change(state);
        cx.notify();
    });
}

impl RenderOnce for Select {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state =
            window.use_keyed_state(ElementId::Name(self.id.clone()), cx, |_, cx| SelectState {
                open: false,
                highlighted: 0,
                focus: cx.focus_handle(),
            });
        let (open, highlighted, focus) = {
            let state = state.read(cx);
            (state.open, state.highlighted, state.focus.clone())
        };
        let variables = *cx.global::<Variables>();
        let width = px(self.width);
        let selected = self.selected;
        let count = self.options.len();
        let on_change = self.on_change;

        let trigger_state = state.clone();
        let trigger_focus = focus.clone();
        let trigger = flex_row()
            .id(ElementId::Name(self.id.clone()))
            .size_full()
            .px(px(variables.padding_8))
            .gap(px(variables.padding_8))
            .justify_between()
            .cursor_pointer()
            .bg(if open {
                variables.element_hover
            } else {
                variables.element
            })
            .text_color(variables.text)
            .hover_style(|s| s.bg(variables.element_hover))
            .on_mouse_down(MouseButton::Left, move |_event, window, cx| {
                window.prevent_default();
                window.focus(&trigger_focus, cx);
                update(&trigger_state, cx, |state| {
                    state.open = !open;
                    state.highlighted = selected.unwrap_or(0);
                });
            })
            .child(self.label)
            .child(icon(icons::CHEVRON_DOWN).text_color(variables.text_secondary));

        let menu = open.then(|| {
            let outside_state = state.clone();
            let items = self.options.into_iter().enumerate().map(|(index, option)| {
                let hover_state = state.clone();
                let click_state = state.clone();
                let on_change = on_change.clone();
                flex_row()
                    .id(ElementId::Name(format!("{}-{index}", self.id).into()))
                    .w_full()
                    .h(px(HEIGHT))
                    .px(px(variables.padding_8))
                    .cursor_pointer()
                    .text_color(if selected == Some(index) {
                        variables.text
                    } else {
                        variables.text_secondary
                    })
                    .when(highlighted == index, |this| {
                        this.bg(variables.element_hover).text_color(variables.text)
                    })
                    .on_mouse_move(move |_event, _window, cx| {
                        if highlighted != index {
                            update(&hover_state, cx, |state| state.highlighted = index);
                        }
                    })
                    .on_click(move |_event, window, cx| {
                        update(&click_state, cx, |state| state.open = false);
                        if let Some(on_change) = &on_change {
                            on_change(index, window, cx);
                        }
                    })
                    .child(option)
            });

            div()
                .absolute()
                .left_0()
                .top(px(HEIGHT + MENU_OFFSET))
                .child(
                    deferred(
                        anchored().snap_to_window().child(
                            flex_col()
                                .id("select-menu")
                                .occlude()
                                .w(width)
                                .bg(variables.element)
                                .border_1()
                                .border_color(variables.element_hover)
                                .on_mouse_down(MouseButton::Left, |_event, window, _cx| {
                                    window.prevent_default();
                                })
                                .on_mouse_down_out(move |_event, _window, cx| {
                                    update(&outside_state, cx, |state| state.open = false);
                                })
                                .children(items),
                        ),
                    )
                    .priority(1),
                )
        });

        div()
            .track_focus(&focus)
            .relative()
            .w(width)
            .h(px(HEIGHT))
            .flex_shrink_0()
            .on_key_down(move |event, window, cx| {
                if !open || count == 0 {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "up" => update(&state, cx, |state| {
                        state.highlighted = (state.highlighted + count - 1) % count;
                    }),
                    "down" => update(&state, cx, |state| {
                        state.highlighted = (state.highlighted + 1) % count;
                    }),
                    "enter" => {
                        let index = state.read(cx).highlighted;
                        update(&state, cx, |state| state.open = false);
                        if let Some(on_change) = &on_change {
                            on_change(index, window, cx);
                        }
                    }
                    "escape" => update(&state, cx, |state| state.open = false),
                    _ => return,
                }
                cx.stop_propagation();
            })
            .child(trigger)
            .children(menu)
    }
}
