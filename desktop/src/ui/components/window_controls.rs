use gpui::*;

#[cfg(any(target_os = "linux", target_os = "windows"))]
use raw_window_handle::RawWindowHandle;
#[cfg(target_os = "linux")]
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle};
#[cfg(target_os = "linux")]
use wayland_backend::client::{Backend, ObjectId};
#[cfg(target_os = "linux")]
use wayland_client::globals::{GlobalListContents, registry_queue_init};
#[cfg(target_os = "linux")]
use wayland_client::protocol::wl_registry::{self, WlRegistry};
#[cfg(target_os = "linux")]
use wayland_client::protocol::wl_surface::WlSurface;
#[cfg(target_os = "linux")]
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
#[cfg(target_os = "linux")]
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::HWND;
#[cfg(target_os = "windows")]
use windows::Win32::UI::WindowsAndMessaging::{SW_RESTORE, ShowWindowAsync};

use crate::ui::{
    components::{
        div::flex_row,
        icons::{self, icon},
    },
    variables::Variables,
};

#[derive(IntoElement)]
pub struct WindowControls {
    titlebar_height: Pixels,
}

impl WindowControls {
    pub fn new(titlebar_height: Pixels) -> Self {
        Self { titlebar_height }
    }
}

impl RenderOnce for WindowControls {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let variables = cx.global::<Variables>();
        let supported = window.window_controls();
        let close_hover: Hsla = Hsla::from(rgba(0xE81120FF));
        let close_active = close_hover.opacity(0.85);
        let hover_bg = Hsla::from(variables.element_hover);
        let use_window_control_area = cfg!(target_os = "windows");

        let mut controls = flex_row().id("window-controls").h(self.titlebar_height);

        if !use_window_control_area {
            controls = controls.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        }

        if supported.minimize {
            controls = controls.child(window_control_button(
                "window-minimize",
                icons::MINIMIZE,
                variables,
                hover_bg,
                hover_bg,
                WindowControlArea::Min,
                use_window_control_area,
                |window, _| window.minimize_window(),
            ));
        }

        if supported.maximize {
            let icon_path = if window.is_maximized() {
                icons::UNMAXIMIZE
            } else {
                icons::MAXIMIZE
            };
            controls = controls.child(window_control_button(
                "window-maximize",
                icon_path,
                variables,
                hover_bg,
                hover_bg,
                WindowControlArea::Max,
                use_window_control_area,
                |window, _| toggle_maximize_window(window),
            ));
        }

        controls.child(window_control_button(
            "window-close",
            icons::X,
            variables,
            close_hover,
            close_active,
            WindowControlArea::Close,
            use_window_control_area,
            |window, cx| {
                crate::ui::app::prepare_window_close(window, cx);
                window.remove_window();
            },
        ))
    }
}

fn window_control_button(
    id: &'static str,
    icon_path: &'static str,
    variables: &Variables,
    hover_bg: Hsla,
    active_bg: Hsla,
    area: WindowControlArea,
    use_window_control_area: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut button = flex_row()
        .id(id)
        .w(px(48.0))
        .h_full()
        .cursor_pointer()
        .justify_center()
        .content_center()
        .text_color(variables.text_secondary)
        .hover(|s| s.bg(hover_bg))
        .active(|s| s.bg(active_bg))
        .child(icon(icon_path));

    if use_window_control_area {
        button = button.window_control_area(area);
    }

    button
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
}

fn toggle_maximize_window(window: &Window) {
    #[cfg(target_os = "windows")]
    {
        if window.is_maximized() {
            if let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window) {
                if let RawWindowHandle::Win32(handle) = handle.as_raw() {
                    unsafe {
                        let hwnd = HWND(handle.hwnd.get() as *mut core::ffi::c_void);
                        let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                    }
                    return;
                }
            }
        }
    }

    window.zoom_window();
}

pub fn raise_window(window: &Window, token: Option<String>) {
    #[cfg(target_os = "linux")]
    if let Some(token) = token {
        match activate_wayland(window, token) {
            Ok(true) => return,
            Ok(false) => {}
            Err(err) => tracing::warn!(?err, "Failed to activate the window"),
        }
    }
    #[cfg(not(target_os = "linux"))]
    drop(token);

    window.activate_window();
}

#[cfg(target_os = "linux")]
struct Activator;

#[cfg(target_os = "linux")]
impl Dispatch<WlRegistry, GlobalListContents> for Activator {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

#[cfg(target_os = "linux")]
delegate_noop!(Activator: ignore XdgActivationV1);

#[cfg(target_os = "linux")]
fn activate_wayland(window: &Window, token: String) -> anyhow::Result<bool> {
    let (Ok(display), Ok(surface)) = (
        HasDisplayHandle::display_handle(window),
        HasWindowHandle::window_handle(window),
    ) else {
        return Ok(false);
    };
    let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(surface)) =
        (display.as_raw(), surface.as_raw())
    else {
        return Ok(false);
    };

    let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    let (globals, queue) = registry_queue_init::<Activator>(&connection)?;
    let activation: XdgActivationV1 = globals.bind(&queue.handle(), 1..=1, ())?;
    let id =
        unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.surface.as_ptr().cast()) }?;
    let surface = WlSurface::from_id(&connection, id)?;
    activation.activate(token, &surface);
    activation.destroy();
    connection.flush()?;
    Ok(true)
}
