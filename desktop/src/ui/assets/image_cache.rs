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
use crate::ui::views::AppView;

const BUFFER: usize = 256;
const FRAME_WINDOW: Duration = Duration::from_secs(60);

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
}

pub fn vleer_cache(id: impl Into<ElementId>) -> VleerImageCacheProvider {
    VleerImageCacheProvider { id: id.into() }
}

pub fn chrome_image_cache() -> VleerImageCacheProvider {
    vleer_cache("vleer-chrome-image-cache")
}

fn view_cache_id() -> ElementId {
    ElementId::Name("vleer-view-image-cache".into())
}

pub fn view_image_cache(_view: AppView) -> VleerImageCacheProvider {
    vleer_cache(view_cache_id())
}

fn shared_view_cache(cx: &mut App) -> Entity<VleerImageCache> {
    let id = view_cache_id();
    let existing = cx.default_global::<CacheRegistry>().0.get(&id).cloned();
    if let Some(cache) = existing {
        return cache;
    }
    let cache = VleerImageCache::new(cx);
    cx.default_global::<CacheRegistry>()
        .0
        .insert(id, cache.clone());
    cache
}

pub fn preload_view_images(uris: Vec<String>, cx: &mut App) {
    if uris.is_empty() {
        return;
    }
    let cache = shared_view_cache(cx);
    cache.update(cx, |cache, cx| {
        for uri in uris {
            let resource = Resource::Embedded(uri.into());
            cache.preload(&resource, cx);
        }
    });
}

pub fn view_images_loaded(uris: &[String], cx: &App) -> bool {
    if uris.is_empty() {
        return true;
    }
    let cache = cx
        .try_global::<CacheRegistry>()
        .and_then(|registry| registry.0.get(&view_cache_id()).cloned());
    let Some(cache) = cache else {
        return false;
    };
    let cache = cache.read(cx);
    uris.iter().all(|uri| {
        let resource = Resource::Embedded(uri.clone().into());
        cache.is_cached(&resource)
    })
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

        let mut stale: Vec<(u64, Instant)> = Vec::new();
        for (hash, (item, _, used)) in &self.cache {
            if is_visible(used) || item.is_loading() {
                continue;
            }
            stale.push((*hash, *used));
        }

        stale.sort_by_key(|(_, used)| *used);
        let overflow = stale.len().saturating_sub(BUFFER);
        let evict: Vec<u64> = stale
            .into_iter()
            .take(overflow)
            .map(|(hash, _)| hash)
            .collect();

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

impl VleerImageCache {
    pub fn is_cached(&self, resource: &Resource) -> bool {
        self.cache
            .get(&hash(resource))
            .and_then(|(item, _, _)| item.get())
            .is_some_and(|result| result.is_ok())
    }

    fn preload(&mut self, resource: &Resource, cx: &mut App) {
        let key = hash(resource);
        if self.cache.contains_key(&key) {
            return;
        }
        let task = load_image_task(resource, cx);
        let slot = Rc::new(RefCell::new(None));
        let slot_for_item = slot.clone();
        let load_task = cx.spawn(async move |cx| {
            let result = task.await;
            *slot.borrow_mut() = Some(result.clone());
            cx.update(|cx| cx.refresh_windows());
        });
        self.cache.insert(
            key,
            (
                CacheItem(slot_for_item, load_task),
                resource.clone(),
                Instant::now(),
            ),
        );
    }
}

fn load_image_task(resource: &Resource, cx: &mut App) -> gpui::Task<ImageResult> {
    if is_vleer_image(resource) {
        let future = VleerImageLoader::load(resource.clone(), cx);
        cx.background_executor().spawn(future)
    } else {
        let future = AssetLogger::<ImageAssetLoader>::load(resource.clone(), cx);
        cx.background_executor().spawn(future)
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

        let task = load_image_task(resource, cx);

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
