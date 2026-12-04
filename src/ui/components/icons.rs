pub const ALBUM: &str = "!bundled:icons/album.svg";
pub const ARROW_LEFT: &str = "!bundled:icons/arrow-left.svg";
pub const ARROW_RIGHT: &str = "!bundled:icons/arrow-right.svg";
pub const ARROW_DOWN: &str = "!bundled:icons/arrow-down.svg";
pub const ARROW_UP: &str = "!bundled:icons/arrow-up.svg";
pub const CHEVRON_DOWN: &str = "!bundled:icons/chevron-down.svg";
pub const ARTIST: &str = "!bundled:icons/artist.svg";
pub const DURATION: &str = "!bundled:icons/duration.svg";
pub const FAVORITE: &str = "!bundled:icons/favorite.svg";
pub const UNFAVORITE: &str = "!bundled:icons/unfavorite.svg";
pub const GENRES: &str = "!bundled:icons/genres.svg";
pub const HOME: &str = "!bundled:icons/home.svg";
pub const NEXT: &str = "!bundled:icons/next.svg";
pub const PAUSE: &str = "!bundled:icons/pause.svg";
pub const PIN: &str = "!bundled:icons/pin.svg";
pub const UNPIN: &str = "!bundled:icons/unpin.svg";
pub const PLAY: &str = "!bundled:icons/play.svg";
pub const PLAYLIST: &str = "!bundled:icons/playlist.svg";
pub const PLUS: &str = "!bundled:icons/plus.svg";
pub const PREVIOUS: &str = "!bundled:icons/previous.svg";
pub const LYRICS: &str = "!bundled:icons/lyrics.svg";
pub const QUEUE: &str = "!bundled:icons/queue.svg";
pub const REPLAY: &str = "!bundled:icons/replay.svg";
pub const REPLAY_1: &str = "!bundled:icons/replay-1.svg";
pub const SEARCH: &str = "!bundled:icons/search.svg";
pub const SETTINGS: &str = "!bundled:icons/settings.svg";
pub const SHUFFLE: &str = "!bundled:icons/shuffle.svg";
pub const SONGS: &str = "!bundled:icons/songs.svg";
pub const VOLUME_1: &str = "!bundled:icons/volume-1.svg";
pub const VOLUME_2: &str = "!bundled:icons/volume-2.svg";
pub const VOLUME_3: &str = "!bundled:icons/volume-3.svg";
pub const VOLUME_4: &str = "!bundled:icons/volume-4.svg";
pub const VOLUME_MUTE: &str = "!bundled:icons/volume-mute.svg";
pub const X: &str = "!bundled:icons/x.svg";
pub const MAXIMIZE: &str = "!bundled:icons/maximize.svg";
pub const UNMAXIMIZE: &str = "!bundled:icons/unmaximize.svg";
pub const MINIMIZE: &str = "!bundled:icons/minimize.svg";
// pub const PROPERTIES: &str = "!bundled:icons/properties.svg";
pub const TRASH: &str = "!bundled:icons/trash.svg";
pub const ERASER: &str = "!bundled:icons/eraser.svg";
pub const UNLINK: &str = "!bundled:icons/unlink.svg";
pub const PLAY_NEXT: &str = "!bundled:icons/play-next.svg";
pub const PLAY_LAST: &str = "!bundled:icons/play-last.svg";
pub const DOTS: &str = "!bundled:icons/dots.svg";
pub const LINK: &str = "!bundled:icons/link.svg";
pub const REMOTE: &str = "!bundled:icons/remote.svg";
pub const DOWNLOAD: &str = "!bundled:icons/download.svg";
pub const UPLOAD: &str = "!bundled:icons/upload.svg";
pub const DOWNLOAD_OFF: &str = "!bundled:icons/download-off.svg";
pub const DOWNLOADED: &str = "!bundled:icons/downloaded.svg";
pub const LOCAL: &str = "!bundled:icons/local.svg";

use gpui::prelude::FluentBuilder;
use gpui::*;

use crate::data::models::{Origin, SourceState};
use crate::ui::variables::Variables;

struct TooltipText(SharedString);

impl Render for TooltipText {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let variables = cx.global::<Variables>();
        div()
            .font_family("Feature Mono")
            .text_size(px(14.0))
            .max_w(px(320.0))
            .px(px(variables.padding_8))
            .py(px(variables.padding_8 / 2.0))
            .bg(variables.element)
            .border_1()
            .border_color(variables.border)
            .text_color(variables.text)
            .child(self.0.clone())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SourceStyle {
    IconOnly,
    LabelOnly,
    IconAndLabel,
}

fn separator(variables: &Variables) -> Div {
    div()
        .flex_shrink_0()
        .text_color(variables.text_secondary)
        .child("\u{00B7}")
}

pub fn source_suffix(
    id: impl Into<SharedString>,
    origin: &Origin,
    variables: &Variables,
    style: SourceStyle,
) -> Option<Div> {
    if !origin.visible() {
        return None;
    }
    Some(
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(variables.padding_8))
            .flex_shrink_0()
            .child(separator(variables))
            .child(source_marker(id, origin, variables, style)),
    )
}

fn state_icon(origin: &Origin) -> Option<&'static str> {
    if let Some(hosts) = &origin.hosts {
        return Some(if hosts.is_empty() { LOCAL } else { REMOTE });
    }
    if origin.streamed > 0 {
        Some(REMOTE)
    } else if origin.downloaded > 0 {
        Some(DOWNLOADED)
    } else if origin.local > 0 || origin.has_local_files {
        Some(LOCAL)
    } else {
        None
    }
}

pub fn source_marker(
    id: impl Into<SharedString>,
    origin: &Origin,
    variables: &Variables,
    style: SourceStyle,
) -> Stateful<Div> {
    let marker = div().id(ElementId::Name(id.into())).flex_shrink_0();
    if !origin.visible() {
        return marker;
    }
    let label = if style != SourceStyle::IconOnly {
        origin.label()
    } else {
        None
    };
    let icon_path = if style != SourceStyle::LabelOnly {
        state_icon(origin)
    } else {
        None
    };
    if label.is_none() && icon_path.is_none() {
        return marker;
    }
    let color = match origin.state {
        SourceState::OnDevice | SourceState::Remote => variables.text_secondary,
        SourceState::Unavailable => variables.warning,
    };
    let origin = origin.clone();
    marker
        .flex()
        .flex_row()
        .items_center()
        .gap(px(variables.padding_8))
        .flex_shrink_0()
        .text_color(color)
        .when_some(icon_path, |this, path| {
            this.child(icon(path).text_color(color))
        })
        .when(icon_path.is_some() && label.is_some(), |this| {
            this.child(separator(variables))
        })
        .when_some(label, |this, label| {
            this.child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(label),
            )
        })
        .tooltip(move |_window, cx| {
            let text: SharedString = origin.describe().into();
            cx.new(|_| TooltipText(text)).into()
        })
}

#[derive(IntoElement)]
pub struct Icon {
    svg: Stateful<Svg>,
}

impl Styled for Icon {
    fn style(&mut self) -> &mut StyleRefinement {
        self.svg.style()
    }
}

impl InteractiveElement for Icon {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.svg.interactivity()
    }
}

impl StatefulInteractiveElement for Icon {}

impl RenderOnce for Icon {
    fn render(mut self, _: &mut Window, cx: &mut App) -> impl gpui::IntoElement {
        let variables = cx.global::<Variables>();

        if self.svg.text_style().color.is_none() {
            self.svg = self.svg.text_color(variables.text_secondary);
        }

        self.svg.w(px(16.0)).h(px(16.0)).flex_shrink_0()
    }
}

pub fn icon(icon: impl Into<SharedString>) -> Icon {
    let icon_str: SharedString = icon.into();
    Icon {
        svg: svg().path(icon_str.clone()).id(icon_str.clone()),
    }
}
pub const WARNING: &str = "!bundled:icons/warning.svg";
