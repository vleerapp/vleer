macro_rules! gpui_global {
    ($($t:ty),+ $(,)?) => {
        $(
            #[cfg(feature = "gpui")]
            impl gpui::Global for $t {}
        )+
    };
}

pub mod data;
pub mod events;
pub mod executor;
pub mod media;
pub mod paths;
pub mod prompt;
pub mod services;
pub mod status;
pub mod update;
