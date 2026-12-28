use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::*;

use crate::ui::{
    variables::Variables,
    views::{ActiveView, AppView},
};

type ChangeHandler = dyn FnMut(f32, &mut Window, &mut App);
type SliderState = (Rc<RefCell<bool>>, Rc<RefCell<bool>>, Rc<RefCell<f32>>);

pub struct ProgressSlider {
    pub(self) id: Option<ElementId>,
    pub(self) style: StyleRefinement,
    pub(self) current_time: f32,
    pub(self) duration: f32,
    pub(self) on_seek: Option<Rc<RefCell<ChangeHandler>>>,
    pub(self) on_scrub: Option<Rc<RefCell<ChangeHandler>>>,
    pub(self) hitbox: Option<Hitbox>,
}

impl ProgressSlider {
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn current_time(mut self, time: f32) -> Self {
        self.current_time = time;
        self
    }

    pub fn duration(mut self, duration: f32) -> Self {
        self.duration = duration;
        self
    }

    pub fn on_seek(mut self, func: impl FnMut(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_seek = Some(Rc::new(RefCell::new(func)));
        self
    }

    pub fn on_scrub(mut self, func: impl FnMut(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_scrub = Some(Rc::new(RefCell::new(func)));
        self
    }

    fn format_time(seconds: f32) -> String {
        let mins = (seconds / 60.0).floor() as i32;
        let secs = (seconds % 60.0).floor() as i32;
        format!("{:01}:{:02}", mins, secs)
    }
}

impl Styled for ProgressSlider {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl Element for ProgressSlider {
    type RequestLayoutState = ();

    type PrepaintState = SliderState;

    fn id(&self) -> Option<ElementId> {
        self.id.clone()
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.refine(&self.style);
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        _: &mut App,
    ) -> Self::PrepaintState {
        self.hitbox = Some(window.insert_hitbox(bounds, HitboxBehavior::Normal));

        window.with_optional_element_state(id, |v: Option<Option<SliderState>>, _| {
            let (hovered, dragging, drag_value) = v.flatten().unwrap_or_else(|| {
                (
                    Rc::new(RefCell::new(false)),
                    Rc::new(RefCell::new(false)),
                    Rc::new(RefCell::new(0.0)),
                )
            });
            (
                (hovered.clone(), dragging.clone(), drag_value.clone()),
                Some((hovered, dragging, drag_value)),
            )
        })
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        (hovered, dragging, drag_value): &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let variables = cx.global::<Variables>();

        let live_progress = if self.duration > 0.0 {
            (self.current_time / self.duration).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let progress = if *dragging.borrow() {
            (*drag_value.borrow()).clamp(0.0, 1.0)
        } else {
            live_progress
        };

        let is_hovered = self
            .hitbox
            .as_ref()
            .map(|h| h.is_hovered(window))
            .unwrap_or(false);
        *hovered.borrow_mut() = is_hovered;

        let bar_height = px(16.0);
        let bar_y = bounds.origin.y + (bounds.size.height - bar_height) / 2.0;

        let filled_width = bounds.size.width * progress;
        if filled_width > px(0.0) {
            let filled_bounds = Bounds {
                origin: Point {
                    x: bounds.origin.x,
                    y: bar_y,
                },
                size: Size {
                    width: filled_width,
                    height: bar_height,
                },
            };

            window.paint_quad(fill(filled_bounds, variables.accent));
        }

        let is_dragging = *dragging.borrow();
        if is_hovered || is_dragging {
            window.set_cursor_style(CursorStyle::PointingHand, self.hitbox.as_ref().unwrap());

            let thumb_width = px(10.0);
            let thumb_height = px(16.0);

            let thumb_x = bounds.origin.x + (bounds.size.width - thumb_width) * progress;
            let thumb_y = bounds.origin.y + (bounds.size.height - thumb_height) / 2.0;

            let thumb_bounds = Bounds {
                origin: Point {
                    x: thumb_x,
                    y: thumb_y,
                },
                size: Size {
                    width: thumb_width,
                    height: thumb_height,
                },
            };

            window.paint_quad(fill(thumb_bounds, variables.text));
        }

        let shown_time = if *dragging.borrow() {
            *drag_value.borrow() * self.duration
        } else {
            self.current_time
        };

        let current = Self::format_time(shown_time);
        let total = Self::format_time(self.duration);
        let time_text = format!("{} / {}", current, total);

        let filled_layout = if filled_width > px(0.0) {
            let filled_runs = [TextRun {
                len: time_text.len(),
                font: Font {
                    family: "Feature Mono".into(),
                    features: Default::default(),
                    fallbacks: None,
                    weight: FontWeight(500.0),
                    style: Default::default(),
                },
                color: Hsla::from(variables.background),
                background_color: None,
                underline: None,
                strikethrough: None,
            }];
            Some(window.text_system().shape_line(
                time_text.clone().into(),
                px(14.0),
                &filled_runs,
                None,
            ))
        } else {
            None
        };

        let unfilled_layout = if filled_width < bounds.size.width {
            let unfilled_runs = [TextRun {
                len: time_text.len(),
                font: Font {
                    family: "Feature Mono".into(),
                    features: Default::default(),
                    fallbacks: None,
                    weight: Default::default(),
                    style: Default::default(),
                },
                color: Hsla::from(variables.accent),
                background_color: None,
                underline: None,
                strikethrough: None,
            }];
            Some(window.text_system().shape_line(
                time_text.clone().into(),
                px(14.0),
                &unfilled_runs,
                None,
            ))
        } else {
            None
        };

        let text_width = unfilled_layout
            .as_ref()
            .map(|layout| layout.width)
            .or_else(|| filled_layout.as_ref().map(|layout| layout.width))
            .unwrap_or(px(0.0));

        let text_x = bounds.origin.x + (bounds.size.width - text_width) / 2.0;
        let text_y = bounds.origin.y + (bounds.size.height - px(14.0)) / 2.0;
        let text_origin = Point {
            x: text_x,
            y: text_y,
        };

        if let Some(filled_layout) = filled_layout {
            let filled_clip = Bounds {
                origin: Point {
                    x: bounds.origin.x,
                    y: bounds.origin.y,
                },
                size: Size {
                    width: filled_width.max(px(1.0)),
                    height: bounds.size.height,
                },
            };
            window.with_content_mask(
                Some(ContentMask {
                    bounds: filled_clip,
                }),
                |window| {
                    filled_layout
                        .paint(text_origin, px(14.0), TextAlign::Left, None, window, cx)
                        .ok();
                },
            );
        }

        if let Some(unfilled_layout) = unfilled_layout {
            let unfilled_clip = Bounds {
                origin: Point {
                    x: bounds.origin.x + filled_width,
                    y: bounds.origin.y,
                },
                size: Size {
                    width: bounds.size.width - filled_width,
                    height: bounds.size.height,
                },
            };
            window.with_content_mask(
                Some(ContentMask {
                    bounds: unfilled_clip,
                }),
                |window| {
                    unfilled_layout
                        .paint(text_origin, px(14.0), TextAlign::Left, None, window, cx)
                        .ok();
                },
            );
        }

        fn compute_value(pos: Point<Pixels>, bounds: Bounds<Pixels>) -> f32 {
            let relative = pos - bounds.origin;
            let relative_x: f32 = relative.x.into();
            let width: f32 = bounds.size.width.into();
            (relative_x / width).clamp(0.0, 1.0)
        }

        if let Some(on_seek) = self.on_seek.as_ref() {
            let func = on_seek.clone();
            let scrub = self.on_scrub.clone();

            let bounds_down = bounds;
            let dragging_down = dragging.clone();
            let drag_value_down = drag_value.clone();
            let scrub_down = scrub.clone();
            let func_down = func.clone();

            window.on_mouse_event(move |ev: &MouseDownEvent, _, window, cx| {
                if !bounds_down.contains(&ev.position) {
                    return;
                }

                window.prevent_default();
                cx.stop_propagation();

                let v = compute_value(ev.position, bounds_down);
                *dragging_down.borrow_mut() = true;
                *drag_value_down.borrow_mut() = v;

                match &scrub_down {
                    Some(scrub) => scrub.borrow_mut()(v, window, cx),
                    None => func_down.borrow_mut()(v, window, cx),
                }
            });

            let bounds_move = bounds;
            let dragging_move = dragging.clone();
            let drag_value_move = drag_value.clone();
            let scrub_move = scrub.clone();

            window.on_mouse_event(move |ev: &MouseMoveEvent, _, window, cx| {
                if !*dragging_move.borrow() {
                    return;
                }

                let v = compute_value(ev.position, bounds_move);
                *drag_value_move.borrow_mut() = v;
                if let Some(scrub) = &scrub_move {
                    scrub.borrow_mut()(v, window, cx);
                }
                window.refresh();
            });

            let bounds_up = bounds;
            let dragging_up = dragging.clone();
            let drag_value_up = drag_value.clone();
            let func_up = func.clone();

            window.on_mouse_event(move |ev: &MouseUpEvent, _, window, cx| {
                if !*dragging_up.borrow() {
                    return;
                }

                *dragging_up.borrow_mut() = false;

                let v = compute_value(ev.position, bounds_up);
                *drag_value_up.borrow_mut() = v;

                func_up.borrow_mut()(v, window, cx);
            });
        }
    }
}

pub fn progress_slider() -> ProgressSlider {
    ProgressSlider {
        id: None,
        style: StyleRefinement::default(),
        current_time: 0.0,
        duration: 0.0,
        on_seek: None,
        on_scrub: None,
        hitbox: None,
    }
}

const PAGE_LOAD_REFRESH: Duration = Duration::from_millis(50);
const PAGE_LOAD_SECONDS: f32 = 1.2;

thread_local! {
    static PAGE_LOADS: RefCell<Vec<(u64, AppView, Instant)>> = const { RefCell::new(Vec::new()) };
    static NEXT_PAGE_LOAD: Cell<u64> = const { Cell::new(0) };
}

pub struct PageLoad(u64);

impl PageLoad {
    pub fn start(view: AppView) -> Self {
        let id = NEXT_PAGE_LOAD.replace(NEXT_PAGE_LOAD.get() + 1);
        PAGE_LOADS.with_borrow_mut(|loads| loads.push((id, view, Instant::now())));
        Self(id)
    }
}

impl Drop for PageLoad {
    fn drop(&mut self) {
        PAGE_LOADS.with_borrow_mut(|loads| loads.retain(|(id, _, _)| *id != self.0));
    }
}

fn page_load_ratio(view: AppView) -> Option<f32> {
    let started = PAGE_LOADS.with_borrow(|loads| {
        loads
            .iter()
            .filter(|(_, loading, _)| *loading == view)
            .map(|(_, _, started)| *started)
            .min()
    })?;
    let elapsed = started.elapsed().as_secs_f32();
    Some(0.1 + 0.8 * (1.0 - (-elapsed / PAGE_LOAD_SECONDS).exp()))
}

pub struct PageLoadBar {
    ratio: Option<f32>,
    _refresh_task: Task<()>,
}

impl PageLoadBar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let task = cx.spawn(async move |this, cx: &mut AsyncApp| {
            loop {
                cx.background_executor().timer(PAGE_LOAD_REFRESH).await;
                let alive = this.update(cx, |this, cx| {
                    let ratio = page_load_ratio(cx.global::<ActiveView>().0);
                    if ratio != this.ratio {
                        this.ratio = ratio;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        Self {
            ratio: None,
            _refresh_task: task,
        }
    }
}

impl Render for PageLoadBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .top_0()
            .left_0()
            .h(px(2.0))
            .w(relative(self.ratio.unwrap_or(0.0)))
            .bg(cx.global::<Variables>().accent)
    }
}
