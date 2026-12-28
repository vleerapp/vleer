pub mod bundled;
pub mod image_cache;

use crate::data::db::Database;
use crate::data::images::{
    decode_limit, resolve_album_image, resolve_genre_cover, resolve_song_image,
};
use crate::data::models::Cuid;
use crate::ui::assets::bundled::BundledAssets;
use gpui::{App, Asset, ImageCacheError, RenderImage, Resource};
use gpui::{AssetSource, Result as GpuiResult};
use image::imageops::FilterType;
use image::{Frame, ImageError};
use rusqlite::{OptionalExtension, params};
use std::borrow::Cow;
use std::sync::Arc;
use url::Url;

const RENDER_SCALE: u32 = 2;

const TRACK_NAMESPACE: &str = "track";
const ALBUM_NAMESPACE: &str = "album";
const GENRE_NAMESPACE: &str = "genre";
const REMOTE_NAMESPACE: &str = "remote";

#[derive(Debug, PartialEq)]
pub enum ImageRequest {
    Stored(String),
    Track(Cuid),
    Album(Cuid),
    Genre(Cuid),
    Remote(String),
}

pub fn remote_cover_uri(url: &str) -> Option<String> {
    is_remote_cover_url(url).then(|| format!("!image://{REMOTE_NAMESPACE}/{url}"))
}

fn is_remote_cover_url(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.port().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed
            .host_str()
            .is_some_and(|host| host.ends_with(".mzstatic.com"))
}

fn fetch_remote_cover(url: &str) -> Result<Vec<u8>, ImageCacheError> {
    let missing = |message: &str| ImageCacheError::Asset(message.to_string().into());
    if !is_remote_cover_url(url) {
        return Err(missing("not a cover url"));
    }
    vleer_core::data::images::cached_artwork(url)
        .map_err(|error| missing(&format!("cover download failed: {error}")))
}

pub enum VleerImageLoader {}

impl Asset for VleerImageLoader {
    type Source = Resource;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(
        source: Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let db = cx.global::<Database>().clone();
        let image_conn = db.image_conn.clone();
        let executor = cx.background_executor().clone();

        async move {
            let path = match &source {
                Resource::Embedded(p) => p.as_ref().to_string(),
                _ => {
                    return Err(ImageCacheError::Asset(
                        "vleer loader expects embedded resource".into(),
                    ));
                }
            };
            let normalized = path.strip_prefix('!').unwrap_or(&path);
            let (request, target) = parse_image_request(normalized).ok_or_else(|| {
                ImageCacheError::Asset(format!("invalid image uri: {}", path).into())
            })?;
            let blur = parse_blur(normalized);

            executor
                .spawn(async move {
                    let image_id = match request {
                        ImageRequest::Stored(id) => id,
                        ImageRequest::Track(song_id) => resolve_song_image(db, song_id)
                            .await
                            .map_err(|e| ImageCacheError::Asset(e.to_string().into()))?,
                        ImageRequest::Album(album_id) => resolve_album_image(db, album_id)
                            .await
                            .map_err(|e| ImageCacheError::Asset(e.to_string().into()))?,
                        ImageRequest::Genre(genre_id) => resolve_genre_cover(db, genre_id)
                            .await
                            .map_err(|e| ImageCacheError::Asset(e.to_string().into()))?,
                        ImageRequest::Remote(url) => {
                            let _permit = decode_limit().acquire().await;
                            return decode_bytes(&fetch_remote_cover(&url)?, target, blur);
                        }
                    };

                    let bytes: Option<Vec<u8>> = {
                        let conn = image_conn.lock();
                        conn.query_row(
                            "SELECT data FROM images WHERE id = ?1",
                            params![image_id],
                            |row| row.get(0),
                        )
                        .optional()
                        .map_err(|e| ImageCacheError::Asset(format!("rusqlite: {}", e).into()))?
                    };
                    let bytes =
                        bytes.ok_or_else(|| ImageCacheError::Asset("image not found".into()))?;

                    let _permit = decode_limit().acquire().await;
                    decode_bytes(&bytes, target, blur)
                })
                .await
        }
    }
}

pub fn bucket_size(size: f32) -> u32 {
    ((size.max(1.0) as u32).div_ceil(64)) * 64
}

pub fn device_size(layout: f32, scale: f32) -> u32 {
    (layout * scale / RENDER_SCALE as f32).ceil() as u32
}

pub fn cover_uri(image_id: Option<&str>, fallback: ImageRequest) -> String {
    match image_id {
        Some(url) if url.starts_with("https://") => format!("!image://{REMOTE_NAMESPACE}/{url}"),
        Some(id) => format!("!image://{id}"),
        None => match fallback {
            ImageRequest::Stored(id) => format!("!image://{id}"),
            ImageRequest::Track(id) => format!("!image://{TRACK_NAMESPACE}/{id}"),
            ImageRequest::Album(id) => format!("!image://{ALBUM_NAMESPACE}/{id}"),
            ImageRequest::Genre(id) => format!("!image://{GENRE_NAMESPACE}/{id}"),
            ImageRequest::Remote(url) => format!("!image://{REMOTE_NAMESPACE}/{url}"),
        },
    }
}

pub fn genre_cover_uri(genre_id: &Cuid) -> String {
    cover_uri(None, ImageRequest::Genre(genre_id.clone()))
}

pub fn is_vleer_image(resource: &Resource) -> bool {
    match resource {
        Resource::Embedded(p) => {
            let s = p.as_ref();
            let normalized = s.strip_prefix('!').unwrap_or(s);
            normalized.starts_with("image://")
        }
        _ => false,
    }
}

fn decode_bytes(
    bytes: &[u8],
    target: Option<u32>,
    blur: Option<f32>,
) -> Result<Arc<RenderImage>, ImageCacheError> {
    let format = image::guess_format(bytes).map_err(image_err)?;
    let decoded = image::load_from_memory_with_format(bytes, format).map_err(image_err)?;

    let decoded = match target {
        Some(size) => {
            let max = size.saturating_mul(RENDER_SCALE);
            let (width, height) = (decoded.width(), decoded.height());
            let short = width.min(height);
            if short > max {
                decoded.resize(
                    (width * max).div_ceil(short),
                    (height * max).div_ceil(short),
                    FilterType::Triangle,
                )
            } else {
                decoded
            }
        }
        None => decoded,
    };
    let decoded = match blur {
        Some(sigma) => decoded.blur(sigma),
        None => decoded,
    };

    let mut data = decoded.into_rgba8();
    for pixel in data.as_chunks_mut::<4>().0.iter_mut() {
        pixel.swap(0, 2);
    }
    let frames: Vec<Frame> = vec![Frame::new(data)];
    Ok(Arc::new(RenderImage::new(frames)))
}

fn image_err(e: ImageError) -> ImageCacheError {
    ImageCacheError::Other(Arc::new(anyhow::Error::new(e)))
}

fn parse_image_request(path: &str) -> Option<(ImageRequest, Option<u32>)> {
    let rest = path.strip_prefix("image://")?;
    let (before, query) = match rest.split_once('?') {
        Some((before, query)) => (before, Some(query)),
        None => (rest, None),
    };
    let before = before.trim_start_matches('/');
    let mut segments = before.split('/');
    let head = segments.next()?;
    if head.is_empty() {
        return None;
    }

    let request = match head {
        TRACK_NAMESPACE | ALBUM_NAMESPACE | GENRE_NAMESPACE => {
            let id = segments.next().filter(|id| !id.is_empty())?;
            let id = Cuid::from(id.to_string());
            match head {
                TRACK_NAMESPACE => ImageRequest::Track(id),
                ALBUM_NAMESPACE => ImageRequest::Album(id),
                _ => ImageRequest::Genre(id),
            }
        }
        REMOTE_NAMESPACE => {
            let url = rest.strip_prefix(REMOTE_NAMESPACE)?.trim_start_matches('/');
            if before.contains('?') {
                return None;
            }
            let url = ["?size=", "?blur="].iter().fold(url, |url, ours| {
                url.split_once(ours).map_or(url, |(url, _)| url)
            });
            ImageRequest::Remote(url.to_string())
        }
        id => ImageRequest::Stored(id.to_string()),
    };

    let size = query.and_then(|query| {
        query.split('&').find_map(|pair| {
            pair.strip_prefix("size=")
                .and_then(|value| value.parse::<u32>().ok())
                .filter(|value| *value > 0)
        })
    });

    Some((request, size))
}

fn parse_blur(path: &str) -> Option<f32> {
    let query = path.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        pair.strip_prefix("blur=")
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| *value > 0.0)
    })
}

pub struct VleerAssetSource;

impl VleerAssetSource {
    pub fn new() -> Self {
        Self
    }
}

impl AssetSource for VleerAssetSource {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let normalized = path.strip_prefix('!').unwrap_or(path);

        let url = Url::parse(normalized)?;
        match url.scheme() {
            "bundled" => BundledAssets::load(url),
            "image" => Ok(None),
            scheme => Err(anyhow::anyhow!("invalid url scheme for resource: {scheme}")),
        }
    }

    fn list(&self, path: &str) -> GpuiResult<Vec<gpui::SharedString>> {
        BundledAssets.list(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(uri: &str) -> ImageRequest {
        parse_image_request(uri).unwrap().0
    }

    #[test]
    fn parses_id_without_size() {
        let (id, size) = parse_image_request("image://abc123").unwrap();
        assert_eq!(id, ImageRequest::Stored("abc123".into()));
        assert_eq!(size, None);
    }

    #[test]
    fn parses_size_query() {
        let (id, size) = parse_image_request("image://abc123?size=36").unwrap();
        assert_eq!(id, ImageRequest::Stored("abc123".into()));
        assert_eq!(size, Some(36));
    }

    #[test]
    fn ignores_zero_and_invalid_sizes() {
        assert_eq!(parse_image_request("image://a?size=0").unwrap().1, None);
        assert_eq!(parse_image_request("image://a?size=xx").unwrap().1, None);
    }

    #[test]
    fn parses_unresolved_requests() {
        assert_eq!(
            request("image://track/song1"),
            ImageRequest::Track(Cuid::from("song1".to_string()))
        );
        assert_eq!(
            request("image://album/album1"),
            ImageRequest::Album(Cuid::from("album1".to_string()))
        );
        assert_eq!(
            parse_image_request("image://track/song1?size=36")
                .unwrap()
                .1,
            Some(36)
        );
    }

    #[test]
    fn stored_digest_is_not_mistaken_for_a_namespace() {
        let digest = "a".repeat(64);
        assert_eq!(
            request(&format!("image://{digest}")),
            ImageRequest::Stored(digest)
        );
    }

    #[test]
    fn remote_covers_round_trip_and_reject_other_hosts() {
        let url = "https://is1-ssl.mzstatic.com/image/thumb/a/600x600bb.jpg";
        let uri = remote_cover_uri(url).unwrap();
        assert_eq!(
            parse_image_request(uri.trim_start_matches('!')).unwrap(),
            (ImageRequest::Remote(url.to_string()), None)
        );
        assert_eq!(
            parse_image_request(&format!("image://{REMOTE_NAMESPACE}/{url}?size=36"))
                .unwrap()
                .1,
            Some(36)
        );
        for other in [
            "http://is1-ssl.mzstatic.com/a.jpg",
            "https://example.com/a.jpg",
            "https://mzstatic.com.evil.example/a.jpg",
            "https://user@is1-ssl.mzstatic.com/a.jpg",
            "not a url",
        ] {
            assert_eq!(remote_cover_uri(other), None, "{other}");
        }
    }

    #[test]
    fn rejects_namespace_without_id() {
        assert_eq!(parse_image_request("image://track"), None);
        assert_eq!(parse_image_request("image://track/"), None);
        assert_eq!(parse_image_request("image://album/"), None);
    }

    #[test]
    fn cover_uri_prefers_the_stored_image() {
        let song = Cuid::from("song1".to_string());
        assert_eq!(
            cover_uri(Some("abc"), ImageRequest::Track(song.clone())),
            "!image://abc"
        );
        assert_eq!(
            cover_uri(None, ImageRequest::Track(song)),
            "!image://track/song1"
        );
    }

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let img = image::DynamicImage::new_rgb8(width, height);
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
        out.into_inner()
    }

    #[test]
    fn decode_downscales_to_requested_size() {
        let bytes = jpeg(1024, 1024);
        let image = decode_bytes(&bytes, Some(36), None).unwrap();
        let size = image.size(0);
        assert_eq!(
            (size.width.0 as u32, size.height.0 as u32),
            (36 * RENDER_SCALE, 36 * RENDER_SCALE),
            "a 1024px cover rendered at 36px must not occupy a full atlas page"
        );
    }

    #[test]
    fn decode_keeps_the_short_side_of_wide_covers() {
        let image = decode_bytes(&jpeg(640, 360), Some(90), None).unwrap();
        let size = image.size(0);
        assert_eq!((size.width.0, size.height.0), (320, 180));
    }

    #[test]
    fn device_size_decodes_to_screen_pixels() {
        assert_eq!(device_size(256.0, 1.25) * RENDER_SCALE, 320);
        assert_eq!(device_size(256.0, 2.0) * RENDER_SCALE, 512);
    }

    #[test]
    fn decode_never_upscales() {
        let bytes = jpeg(64, 64);
        let image = decode_bytes(&bytes, Some(512), None).unwrap();
        let size = image.size(0);
        assert_eq!((size.width.0 as u32, size.height.0 as u32), (64, 64));
    }

    #[test]
    fn decode_without_size_keeps_original() {
        let bytes = jpeg(200, 200);
        let image = decode_bytes(&bytes, None, None).unwrap();
        let size = image.size(0);
        assert_eq!((size.width.0 as u32, size.height.0 as u32), (200, 200));
    }
}
