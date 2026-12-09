use std::{
    cell::RefCell,
    mem::take,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use gpui::{
    App, AppContext, Asset, AssetLogger, ElementId, Entity, ImageAssetLoader, ImageCache,
    ImageCacheError, ImageCacheProvider, ImageSource, RenderImage, Resource, hash,
};
use rustc_hash::{FxBuildHasher, FxHashMap};
use tracing::{error, trace};

use crate::data::images::is_missing_image;
use crate::ui::assets::{VleerImageLoader, is_vleer_image};
use crate::ui::components::context_menu::CoversChanged;
use crate::ui::views::{ActiveView, AppView};

const BUFFER: usize = 10;
const FRAME_WINDOW: Duration = Duration::from_millis(50);

pub fn init(cx: &mut App) {
    cx.observe_global::<CoversChanged>(|cx| {
        let caches: Vec<Entity<VleerImageCache>> = cx
            .default_global::<CacheRegistry>()
            .0
            .values()
            .cloned()
            .collect();
        for cache in caches {
            cache.update(cx, |cache, cx| cache.drop_missing(cx));
        }
        cx.refresh_windows();
    })
    .detach();

    let mut recent = [AppView::Home; 2];
    cx.observe_global::<ActiveView>(move |cx| {
        let view = cx.global::<ActiveView>().0;
        if view == recent[0] {
            return;
        }
        let stale = recent[1];
        recent = [view, recent[0]];
        if !recent.contains(&stale) {
            cx.default_global::<CacheRegistry>()
                .0
                .remove(&view_cache_id(stale));
        }
    })
    .detach();
}

pub fn vleer_cache(id: impl Into<ElementId>) -> VleerImageCacheProvider {
    VleerImageCacheProvider { id: id.into() }
}

pub fn chrome_image_cache() -> VleerImageCacheProvider {
    vleer_cache("vleer-chrome-image-cache")
}

fn view_cache_id(view: AppView) -> ElementId {
    ElementId::Name(format!("vleer-view-image-cache-{}", view.title()).into())
}

pub fn view_image_cache(view: AppView) -> VleerImageCacheProvider {
    vleer_cache(view_cache_id(view))
}

pub struct VleerImageCacheProvider {
    id: ElementId,
}

#[derive(Default)]
struct CacheRegistry(FxHashMap<ElementId, Entity<VleerImageCache>>);

impl gpui::Global for CacheRegistry {}

impl ImageCacheProvider for VleerImageCacheProvider {
    fn provide(&mut self, _window: &mut gpui::Window, cx: &mut App) -> gpui::AnyImageCache {
        let existing = cx
            .default_global::<CacheRegistry>()
            .0
            .get(&self.id)
            .cloned();
        let cache = existing.unwrap_or_else(|| {
            let cache = VleerImageCache::new(cx);
            cx.default_global::<CacheRegistry>()
                .0
                .insert(self.id.clone(), cache.clone());
            cache
        });
        cache.into()
    }
}

type ImageResult = Result<Arc<RenderImage>, ImageCacheError>;

struct CacheItem(
    Rc<RefCell<Option<ImageResult>>>,
    #[allow(dead_code)] gpui::Task<()>,
);

impl CacheItem {
    fn get(&self) -> Option<ImageResult> {
        self.0.borrow().clone()
    }

    fn is_loading(&self) -> bool {
        self.0.borrow().is_none()
    }
}

pub struct VleerImageCache {
    cache: FxHashMap<u64, (CacheItem, Resource, Instant)>,
    newest: Instant,
    notify_pending: Arc<AtomicBool>,
}

impl VleerImageCache {
    pub fn new(cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            trace!("Creating VleerImageCache");
            cx.on_release(|this: &mut Self, cx| {
                for (idx, (image, resource, _)) in take(&mut this.cache) {
                    if let Some(Ok(image)) = image.get() {
                        trace!("Dropping image {idx}");
                        cx.drop_image(image, None);
                    }

                    ImageSource::Resource(resource).remove_asset(cx);
                }
            })
            .detach();

            VleerImageCache {
                cache: FxHashMap::with_hasher(FxBuildHasher),
                newest: Instant::now(),
                notify_pending: Arc::new(AtomicBool::new(false)),
            }
        })
    }

    fn drop_missing(&mut self, cx: &mut App) {
        let missing: Vec<u64> = self
            .cache
            .iter()
            .filter(|(_, (item, _, _))| {
                matches!(
                    item.get(),
                    Some(Err(gpui::ImageCacheError::Asset(message))) if is_missing_image(message.as_ref())
                )
            })
            .map(|(hash, _)| *hash)
            .collect();

        for hash in missing {
            if let Some((_, resource, _)) = self.cache.remove(&hash) {
                ImageSource::Resource(resource).remove_asset(cx);
            }
        }
    }

    fn evict_stale(&mut self, window: &mut gpui::Window, cx: &mut App) {
        let cutoff = self.newest.checked_sub(FRAME_WINDOW);
        let is_visible = |used: &Instant| cutoff.is_none_or(|cutoff| *used >= cutoff);

        let mut loading: Vec<u64> = Vec::new();
        let mut stale: Vec<(u64, Instant)> = Vec::new();
        for (hash, (item, _, used)) in &self.cache {
            if is_visible(used) {
                continue;
            }
            if item.is_loading() {
                loading.push(*hash);
            } else {
                stale.push((*hash, *used));
            }
        }

        stale.sort_by_key(|(_, used)| *used);
        let overflow = stale.len().saturating_sub(BUFFER);
        let evict = loading
            .into_iter()
            .chain(stale.into_iter().take(overflow).map(|(hash, _)| hash));

        for hash in evict {
            let Some((item, resource, _)) = self.cache.remove(&hash) else {
                continue;
            };

            if let Some(Ok(image)) = item.get() {
                cx.drop_image(image, Some(window));
            }

            ImageSource::Resource(resource).remove_asset(cx);
        }
    }
}

impl ImageCache for VleerImageCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut gpui::Window,
        cx: &mut App,
    ) -> Option<Result<Arc<gpui::RenderImage>, gpui::ImageCacheError>> {
        let hash = hash(resource);
        let now = Instant::now();

        if let Some(item) = self.cache.get_mut(&hash) {
            item.2 = now;
            let result = item.0.get();
            self.newest = now;
            return result;
        }

        self.evict_stale(window, cx);

        let task = if is_vleer_image(resource) {
            let future = VleerImageLoader::load(resource.clone(), cx);
            cx.background_executor().spawn(future)
        } else {
            let future = AssetLogger::<ImageAssetLoader>::load(resource.clone(), cx);
            cx.background_executor().spawn(future)
        };

        let slot = Rc::new(RefCell::new(None));
        let slot_for_item = slot.clone();

        let entity = window.current_view();
        let notify_pending = self.notify_pending.clone();

        let load_task = window.spawn(cx, async move |cx| {
            let result = task.await;
            *slot.borrow_mut() = Some(result.clone());

            match result {
                Err(gpui::ImageCacheError::Asset(message))
                    if is_missing_image(message.as_ref()) =>
                {
                    trace!("no cover image for {message}");
                }
                Err(err) => error!("error loading image into cache: {:?}", err),
                Ok(_) => {}
            }

            if !notify_pending.swap(true, Ordering::AcqRel) {
                let notify_pending = notify_pending.clone();
                cx.update(move |_, cx| {
                    notify_pending.store(false, Ordering::Release);
                    cx.notify(entity);
                })
                .ok();
            }
        });

        self.cache.insert(
            hash,
            (CacheItem(slot_for_item, load_task), resource.clone(), now),
        );
        self.newest = now;

        None
    }
}
