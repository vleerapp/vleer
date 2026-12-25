macro_rules! gpui_global {
    ($($t:ty),+ $(,)?) => {
        $(
            #[cfg(feature = "gpui")]
            impl gpui::Global for $t {}
        )+
    };
}

pub mod db;
pub mod ids;
pub mod models;
pub mod search;
