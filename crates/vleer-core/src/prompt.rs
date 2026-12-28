use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

pub enum Ask {
    Code {
        title: String,
        message: String,
    },

    Dialog {
        title: String,
        message: String,
        buttons: Vec<String>,
    },
}

pub enum Answer {
    Text(String),
    Choice(usize),
}

type Handler = Box<dyn Fn(Ask) -> Option<Answer> + Send + Sync>;

static HANDLER: OnceLock<Handler> = OnceLock::new();
static DIALOGS: AtomicUsize = AtomicUsize::new(0);

pub fn dialogs_shown() -> usize {
    DIALOGS.load(Ordering::SeqCst)
}

pub fn set_handler(handler: Handler) -> bool {
    HANDLER.set(handler).is_ok()
}

pub fn ask(question: Ask) -> Option<Answer> {
    if matches!(question, Ask::Dialog { .. }) {
        DIALOGS.fetch_add(1, Ordering::SeqCst);
    }
    match HANDLER.get() {
        Some(handler) => handler(question),
        None => {
            tracing::warn!("apple asks for input but no prompt handler is installed");
            None
        }
    }
}
