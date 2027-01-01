mod catalog;
mod library;
mod token;
mod ttml;

#[cfg(any(test, feature = "test-support"))]
pub mod mock;
#[cfg(test)]
mod tests;

pub use catalog::{
    AppleCatalog, CatalogAlbum, CatalogArtist, CatalogPlaylist, CatalogSong, Charts, SearchResults,
    Shelf,
};
pub use token::developer_token;

use anyhow::{Context, Result, anyhow, bail};
use reqwest::Method;
use reqwest::blocking::{Client as Http, RequestBuilder, Response};
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE};
use reqwest::redirect::Policy;
use serde_json::Value;
use std::collections::HashSet;
use std::io::Read;
use std::sync::OnceLock;
use std::time::Duration;

const API_ORIGIN: &str = "https://amp-api.music.apple.com";
const WEB_ORIGIN: &str = "https://music.apple.com";
const PLAY_ORIGIN: &str = "https://play.music.apple.com";
const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36";
const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 10_000;
const MAX_COVER_BYTES: u64 = 16 * 1024 * 1024;
const FULL_COVER_SIZE: u32 = 10_000;
const FALLBACK_LANGUAGES: [&str; 2] = ["en-GB", "en-US"];

#[derive(Clone)]
pub struct Session {
    dev_token: String,
    music_token: String,
    api: Http,
    media: Http,
    api_base: String,
    play_base: String,
    preferred: Vec<String>,
    language: OnceLock<String>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("api_base", &self.api_base)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: Option<usize>,
}

#[derive(Debug)]
pub enum AppleError {
    SignedOut(String),
    Unavailable(String),
}

impl std::fmt::Display for AppleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SignedOut(detail) => write!(f, "signed out of apple music: {detail}"),
            Self::Unavailable(detail) => write!(f, "not available on apple music: {detail}"),
        }
    }
}

impl std::error::Error for AppleError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artwork {
    pub width: u32,
    pub height: u32,
    pub template: String,
}

impl Artwork {
    pub fn url(&self, size: u32) -> String {
        let side = [self.width, self.height]
            .into_iter()
            .filter(|side| *side > 0)
            .fold(size, u32::min)
            .max(1);
        self.template.replace("{w}x{h}", &format!("{side}x{side}"))
    }
}

fn http_client(redirects: Policy) -> Result<Http> {
    let builder = Http::builder()
        .user_agent(USER_AGENT)
        .redirect(redirects)
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(120))
        .pool_idle_timeout(Duration::from_secs(20));
    #[cfg(target_os = "android")]
    let builder = builder.tls_certs_only(
        webpki_root_certs::TLS_SERVER_ROOT_CERTS
            .iter()
            .filter_map(|root| reqwest::Certificate::from_der(root).ok()),
    );
    builder.build().context("could not create the http client")
}

impl Session {
    pub fn new(music_token: &str) -> Result<Self> {
        let dev_token = developer_token()?;
        let mut session = Self::build(API_ORIGIN, &dev_token, music_token)?;
        session.preferred = sys_locale::get_locales().collect();
        session.play_base = PLAY_ORIGIN.to_string();
        Ok(session)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_base(api_base: &str, dev_token: &str, music_token: &str) -> Self {
        Self::build(api_base, dev_token, music_token).expect("http client")
    }

    fn build(api_base: &str, dev_token: &str, music_token: &str) -> Result<Self> {
        Ok(Self {
            dev_token: dev_token.to_string(),
            music_token: music_token.to_string(),

            api: http_client(Policy::none())?,
            media: http_client(Policy::default())?,
            api_base: api_base.to_string(),
            play_base: api_base.to_string(),
            preferred: Vec::new(),
            language: OnceLock::new(),
        })
    }

    fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let mut query = query.to_vec();
        if let Some(language) = self.language.get()
            && !names_language(path)
        {
            query.push(("l", language));
        }
        let response = send(self.call(Method::GET, path).query(&query))?;
        serde_json::from_reader(response).context("apple music sent an invalid reply")
    }

    fn call(&self, method: Method, path: &str) -> RequestBuilder {
        self.request(method, format!("{}{path}", self.api_base))
    }

    fn request(&self, method: Method, url: String) -> RequestBuilder {
        self.api
            .request(method, url)
            .bearer_auth(&self.dev_token)
            .header("media-user-token", &self.music_token)
            .header("Origin", WEB_ORIGIN)
    }

    fn post(&self, path: &str, query: &[(&str, &str)], body: Option<&Value>) -> Result<Value> {
        let request = self.call(Method::POST, path).query(query);
        write(match body {
            Some(body) => with_json(request, body),
            None => request.header(CONTENT_LENGTH, "0"),
        })
    }

    fn put(&self, path: &str, body: &Value) -> Result<()> {
        write(with_json(self.call(Method::PUT, path), body)).map(drop)
    }

    fn delete(&self, path: &str) -> Result<()> {
        write(self.call(Method::DELETE, path)).map(drop)
    }

    fn pages(&self, path: &str, wanted: usize, mut visit: impl FnMut(&Value)) -> Result<()> {
        let limit = PAGE_SIZE.to_string();
        let mut next = path.to_string();
        let mut seen = HashSet::new();
        while seen.len() < MAX_PAGES && seen.insert(next.clone()) {
            let query: &[(&str, &str)] = if next.contains("limit=") {
                &[]
            } else {
                &[("limit", &limit)]
            };
            let reply = self.get(&next, query)?;
            visit(&reply);
            match reply["next"].as_str() {
                None => return Ok(()),
                Some(_) if seen.len() >= wanted => return Ok(()),
                Some(link) if link.starts_with("/v1/") => next = keep_include(path, link),
                Some(_) => bail!("apple music sent an unexpected page link"),
            }
        }
        bail!("apple music paging did not end")
    }

    fn collect<T>(&self, path: &str, parse: impl Fn(&Value) -> Option<T>) -> Result<Vec<T>> {
        self.collect_up_to(path, MAX_PAGES, parse)
    }

    fn collect_up_to<T>(
        &self,
        path: &str,
        wanted: usize,
        parse: impl Fn(&Value) -> Option<T>,
    ) -> Result<Vec<T>> {
        let mut items = Vec::new();
        self.pages(path, wanted, |reply| {
            items.extend(list(&reply["data"]).iter().filter_map(&parse));
        })?;
        Ok(items)
    }

    pub fn storefront(&self) -> Result<String> {
        let reply = self.get("/v1/me/storefront", &[])?;
        let storefront = &reply["data"][0];
        let supported = texts(&storefront["attributes"]["supportedLanguageTags"]);
        if let Some(language) = pick_language(&self.preferred, &supported) {
            let _ = self.language.set(language);
        }
        text(&storefront["id"]).ok_or_else(|| anyhow!("apple music sent no storefront"))
    }

    pub fn lyrics(&self, storefront: &str, song_id: &str) -> Result<Option<String>> {
        let song = format!(
            "/v1/catalog/{}/songs/{}",
            segment(storefront)?,
            segment(song_id)?
        );
        for kind in ["syllable-lyrics", "lyrics"] {
            match self.get(&format!("{song}/{kind}"), &[]) {
                Ok(reply) => {
                    if let Some(ttml) = text(&reply["data"][0]["attributes"]["ttml"]) {
                        return Ok(Some(ttml));
                    }
                }
                Err(e)
                    if matches!(
                        e.downcast_ref::<AppleError>(),
                        Some(AppleError::Unavailable(_))
                    ) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(None)
    }

    pub fn cover(&self, cover_id: &str) -> Result<Vec<u8>> {
        fetch_cover(&self.media, cover_id)
    }
}

pub fn full_cover(cover_id: &str) -> Result<Vec<u8>> {
    let http = http_client(Policy::default())?;
    match sized_cover(cover_id, FULL_COVER_SIZE) {
        Some(url) => fetch_cover(&http, &url).or_else(|_| fetch_cover(&http, cover_id)),
        None => fetch_cover(&http, cover_id),
    }
}

fn fetch_cover(http: &Http, cover_id: &str) -> Result<Vec<u8>> {
    if !cover_id.starts_with("https://") {
        bail!("artwork address must be an https url");
    }
    let response = http
        .get(cover_id)
        .send()
        .context("could not fetch the artwork")?;
    let status = response.status();
    if !status.is_success() {
        bail!("artwork request returned status {status}");
    }
    read_image(response)
}

fn sized_cover(url: &str, size: u32) -> Option<String> {
    let (head, name) = url.rsplit_once('/')?;
    let (width, rest) = name.split_once('x')?;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if width.is_empty() || digits == 0 || !width.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(format!("{head}/{size}x{size}{}", &rest[digits..]))
}

fn send(request: RequestBuilder) -> Result<Response> {
    let response = request.send().context("could not reach apple music")?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body: Value = serde_json::from_reader(response).unwrap_or_default();
    let error = &body["errors"][0];
    let detail = error["detail"]
        .as_str()
        .or_else(|| error["title"].as_str())
        .unwrap_or("no detail")
        .to_string();
    Err(match status.as_u16() {
        401 | 403 => AppleError::SignedOut(detail).into(),
        404 => AppleError::Unavailable(detail).into(),
        _ => anyhow!("apple music error {status}: {detail}"),
    })
}

fn write(request: RequestBuilder) -> Result<Value> {
    Ok(serde_json::from_reader(send(request)?).unwrap_or_default())
}

fn with_json(request: RequestBuilder, body: &Value) -> RequestBuilder {
    request
        .header(CONTENT_TYPE, "application/json")
        .body(body.to_string())
}

fn keep_include(path: &str, link: &str) -> String {
    let include = path
        .split_once('?')
        .and_then(|(_, query)| query.split('&').find(|pair| pair.starts_with("include=")));
    match include {
        Some(include) if !link.contains("include=") => {
            let separator = if link.contains('?') { '&' } else { '?' };
            format!("{link}{separator}{include}")
        }
        _ => link.to_string(),
    }
}

fn names_language(path: &str) -> bool {
    path.split_once('?')
        .is_some_and(|(_, query)| query.split('&').any(|pair| pair.starts_with("l=")))
}

fn pick_language(preferred: &[String], supported: &[String]) -> Option<String> {
    preferred
        .iter()
        .map(String::as_str)
        .chain(FALLBACK_LANGUAGES)
        .find_map(|wanted| closest_language(wanted, supported))
}

fn closest_language(wanted: &str, supported: &[String]) -> Option<String> {
    let shared = |tag: &str| {
        tag.split('-')
            .zip(wanted.split('-'))
            .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
            .count()
    };
    supported
        .iter()
        .rev()
        .max_by_key(|tag| shared(tag))
        .filter(|tag| shared(tag) > 0)
        .cloned()
}

fn read_image(reader: impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_COVER_BYTES + 1)
        .read_to_end(&mut bytes)
        .context("the artwork download was interrupted")?;
    if bytes.len() as u64 > MAX_COVER_BYTES {
        bail!("the artwork is too large");
    }
    let signatures: [&[u8]; 4] = [&[0xFF, 0xD8], b"\x89PNG", b"GIF", b"RIFF"];
    if !signatures.iter().any(|sig| bytes.starts_with(sig)) {
        bail!("the artwork is not an image");
    }
    Ok(bytes)
}

fn segment(id: &str) -> Result<&str> {
    let safe = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    if id.is_empty() || id == "." || id == ".." || !id.chars().all(safe) {
        bail!("invalid apple music id");
    }
    Ok(id)
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
}

fn texts(value: &Value) -> Vec<String> {
    list(value).iter().filter_map(text).collect()
}

const EVERY_GENRE: [&str; 6] = ["Music", "Musik", "Musique", "Musica", "Música", "Muziek"];

fn genres(value: &Value) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    texts(value)
        .into_iter()
        .filter(|genre| !EVERY_GENRE.contains(&genre.as_str()))
        .filter(|genre| seen.insert(genre.to_lowercase()))
        .collect()
}

fn count(value: &Value) -> Option<u32> {
    value.as_u64().and_then(|n| u32::try_from(n).ok())
}

fn artwork(value: &Value) -> Option<Artwork> {
    Some(Artwork {
        width: count(&value["width"]).unwrap_or(0),
        height: count(&value["height"]).unwrap_or(0),
        template: text(&value["url"])?,
    })
}
