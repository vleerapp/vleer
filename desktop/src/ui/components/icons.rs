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
pub const APPLE: &str = "!bundled:icons/apple.svg";

use gpui::*;

use crate::data::models::{BadgeIcon, Origin, SourceBadge};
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

const BADGE_GAP: f32 = 4.0;
const BADGE_PADDING: f32 = 6.0;
pub const BADGE_HEIGHT: f32 = 22.0;
const BADGE_ICON: f32 = 16.0;
const BADGE_TEXT: f32 = 12.0;
const BADGE_CHAR: f32 = 7.3;
const BADGE_NAME_CHARS: usize = 16;
const BADGE_TINT: f32 = 0.14;

fn badge_path(icon: BadgeIcon) -> &'static str {
    match icon {
        BadgeIcon::Local => LOCAL,
        BadgeIcon::Remote => REMOTE,
        BadgeIcon::Apple => APPLE,
        BadgeIcon::Downloaded => DOWNLOADED,
        BadgeIcon::Unavailable => WARNING,
    }
}

fn badge_width(name: &str) -> f32 {
    let chars = name.chars().count().min(BADGE_NAME_CHARS) as f32;
    BADGE_PADDING * 2.0 + BADGE_ICON + BADGE_GAP + chars * BADGE_CHAR
}

pub fn badges_width<'a>(names: impl IntoIterator<Item = &'a str>) -> f32 {
    names
        .into_iter()
        .map(|name| badge_width(name) + BADGE_GAP)
        .sum()
}

pub fn source_badge(badge: &SourceBadge, variables: &Variables) -> Div {
    let color = badge_color(badge, variables);
    badge_box(badge, color).child(
        div()
            .max_w(px(BADGE_NAME_CHARS as f32 * BADGE_CHAR))
            .whitespace_nowrap()
            .overflow_x_hidden()
            .text_ellipsis()
            .text_size(px(BADGE_TEXT))
            .line_height(px(BADGE_HEIGHT))
            .text_color(color)
            .child(badge.name.clone()),
    )
}

fn badge_color(badge: &SourceBadge, variables: &Variables) -> Rgba {
    match (badge.icon, badge.color) {
        (BadgeIcon::Unavailable, _) => variables.warning,
        (_, Some(color)) => rgb(color),
        (_, None) => variables.text_secondary,
    }
}

fn badge_box(badge: &SourceBadge, color: Rgba) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_shrink_0()
        .gap(px(BADGE_GAP))
        .h(px(BADGE_HEIGHT))
        .px(px(BADGE_PADDING))
        .bg(Rgba {
            a: BADGE_TINT,
            ..color
        })
        .child(icon(badge_path(badge.icon)).text_color(color))
}

pub fn source_suffix(
    id: impl Into<SharedString>,
    origin: &Origin,
    variables: &Variables,
) -> Option<Stateful<Div>> {
    origin
        .visible()
        .then(|| source_badges(id, origin, variables))
}

pub fn source_badges(
    id: impl Into<SharedString>,
    origin: &Origin,
    variables: &Variables,
) -> Stateful<Div> {
    badge_row(id, origin, |badge| source_badge(badge, variables))
}

pub fn source_icons(
    id: impl Into<SharedString>,
    origin: &Origin,
    variables: &Variables,
) -> Stateful<Div> {
    badge_row(id, origin, |badge| source_icon(badge, variables))
}

pub fn source_icon(badge: &SourceBadge, variables: &Variables) -> Div {
    badge_box(badge, badge_color(badge, variables)).px(px((BADGE_HEIGHT - BADGE_ICON) / 2.0))
}

fn badge_row(
    id: impl Into<SharedString>,
    origin: &Origin,
    draw: impl Fn(&SourceBadge) -> Div,
) -> Stateful<Div> {
    let row = div()
        .id(ElementId::Name(id.into()))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(BADGE_GAP))
        .flex_shrink_0();
    let badges = origin.badges();
    if badges.is_empty() {
        return row;
    }
    let origin = origin.clone();
    row.children(badges.iter().map(draw))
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
