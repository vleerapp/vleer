use futures::channel::mpsc;

#[derive(Default)]
pub struct QueueChanged;

#[derive(Clone, Debug)]
#[allow(clippy::enum_variant_names)]
pub enum BackgroundUiEvent {
    HomeDataChanged,
    LibraryDataChanged,
    CoversChanged,
    LoudnessChanged,
    DownloadFinished,
    ServerConfigChanged,
    ServersChanged,
    QueueChanged,
    SongsReplaced(std::sync::Arc<crate::data::models::ServerRemoval>),
}

#[derive(Clone)]
pub struct BackgroundUiNotifier {
    tx: mpsc::UnboundedSender<BackgroundUiEvent>,
}

impl BackgroundUiNotifier {
    pub fn new(tx: mpsc::UnboundedSender<BackgroundUiEvent>) -> Self {
        Self { tx }
    }

    pub fn notify(&self, event: BackgroundUiEvent) {
        let _ = self.tx.unbounded_send(event);
    }
}

gpui_global!(QueueChanged, BackgroundUiNotifier);
