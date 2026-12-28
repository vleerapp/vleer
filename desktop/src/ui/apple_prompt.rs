use std::sync::mpsc;

use gpui::*;
use vleer_core::prompt::{self, Answer, Ask};

use crate::ui::components::button::{Button, ButtonVariant};
use crate::ui::components::div::{flex_col, flex_row};
use crate::ui::components::input::{InputEvent, TextInput};
use crate::ui::components::pane::pane;
use crate::ui::variables::Variables;

#[derive(Default)]
struct OpenPrompt(Option<Entity<ApplePrompt>>);

impl Global for OpenPrompt {}

pub fn current(cx: &App) -> Option<Entity<ApplePrompt>> {
    cx.try_global::<OpenPrompt>()?.0.clone()
}

pub fn init(cx: &mut App) {
    let (questions, mut incoming) = tokio::sync::mpsc::unbounded_channel();
    prompt::set_handler(Box::new(move |ask| {
        let (reply, answer) = mpsc::channel();
        questions.send((ask, reply)).ok()?;
        answer.recv().ok()
    }));
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some((ask, reply)) = incoming.recv().await {
            cx.update(|cx| open(ask, reply, cx));
        }
    })
    .detach();
}

fn open(ask: Ask, reply: mpsc::Sender<Answer>, cx: &mut App) {
    let prompt = cx.new(|cx| ApplePrompt::new(ask, reply, cx));
    cx.set_global(OpenPrompt(Some(prompt)));
    crate::tray::show_window(cx);
    cx.refresh_windows();
}

pub struct ApplePrompt {
    title: SharedString,
    message: SharedString,
    code: Option<Entity<TextInput>>,
    buttons: Vec<SharedString>,
    reply: mpsc::Sender<Answer>,
    focused: bool,
    _submit: Option<Subscription>,
}

impl ApplePrompt {
    fn new(ask: Ask, reply: mpsc::Sender<Answer>, cx: &mut Context<Self>) -> Self {
        match ask {
            Ask::Code { title, message } => {
                let code = cx.new(|cx| TextInput::new(cx, "Verification code"));
                let submit = cx.subscribe(&code, |this, _, event, cx| {
                    if let InputEvent::Submit(code) = event {
                        this.close(Some(Answer::Text(code.clone())), cx);
                    }
                });
                let title = if title.is_empty() {
                    "Verification code".to_string()
                } else {
                    title
                };
                let message = if message.is_empty() {
                    "Enter the 6-digit code from your Apple device or text message.".to_string()
                } else {
                    message
                };
                Self {
                    title: title.into(),
                    message: message.into(),
                    code: Some(code),
                    buttons: vec!["Cancel".into(), "Continue".into()],
                    reply,
                    focused: false,
                    _submit: Some(submit),
                }
            }
            Ask::Dialog {
                title,
                message,
                mut buttons,
            } => {
                if buttons.is_empty() {
                    buttons.push("OK".to_string());
                }
                Self {
                    title: title.into(),
                    message: message.into(),
                    code: None,
                    buttons: buttons.into_iter().map(Into::into).collect(),
                    reply,
                    focused: false,
                    _submit: None,
                }
            }
        }
    }

    fn close(&mut self, answer: Option<Answer>, cx: &mut Context<Self>) {
        match answer {
            Some(answer) => {
                let _ = self.reply.send(answer);
            }
            None => self.reply = mpsc::channel().0,
        }
        cx.set_global(OpenPrompt::default());
        cx.refresh_windows();
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        let answer = match &self.code {
            None => Some(Answer::Choice(index)),
            Some(code) if index == 1 => Some(Answer::Text(code.read(cx).text().to_string())),
            Some(_) => None,
        };
        self.close(answer, cx);
    }
}

impl Render for ApplePrompt {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focused
            && let Some(code) = &self.code
        {
            window.focus(&code.focus_handle(cx), cx);
            self.focused = true;
        }
        let screen = window.viewport_size();
        let variables = cx.global::<Variables>();
        let last = self.buttons.len().saturating_sub(1);
        let buttons = self.buttons.iter().enumerate().map(|(index, label)| {
            let view = cx.entity();
            Button::new(format!("apple-prompt-{index}"))
                .variant(if index == last {
                    ButtonVariant::Accent
                } else {
                    ButtonVariant::Default
                })
                .child(label.clone())
                .on_click(move |_event, _window, cx| {
                    view.update(cx, |this, cx| this.choose(index, cx));
                })
        });

        let body = flex_col()
            .w_full()
            .p(px(variables.padding_16))
            .gap(px(variables.padding_16))
            .bg(variables.background)
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .text_color(variables.text_secondary)
                    .child(self.message.clone()),
            )
            .children(self.code.clone())
            .child(
                flex_row()
                    .justify_end()
                    .gap(px(variables.padding_8))
                    .children(buttons),
            );

        anchored().position(point(px(0.0), px(0.0))).child(
            div()
                .id("apple-prompt")
                .occlude()
                .line_height(px(14.0))
                .w(screen.width)
                .h(screen.height)
                .flex()
                .items_center()
                .justify_center()
                .bg(Rgba {
                    a: 0.8,
                    ..variables.background
                })
                .child(
                    div()
                        .w(px(420.0))
                        .child(pane("apple-prompt-pane").title("Apple Music").child(body)),
                ),
        )
    }
}
