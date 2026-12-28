use anyhow::{Context, Result, anyhow, bail};
use reqwest::blocking::Client as Http;
use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const WEB_ORIGIN: &str = "https://music.apple.com";
const SCRIPT_PREFIX: &str = "/assets/index~";
const ISSUER: &str = "AMPWebPlay";
const CACHE_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

static CACHE: Mutex<Option<(String, Instant)>> = Mutex::new(None);

pub fn developer_token() -> Result<String> {
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((token, fetched)) = cache.as_ref()
        && fetched.elapsed() < CACHE_FOR
    {
        return Ok(token.clone());
    }
    let token = fetch_developer_token(WEB_ORIGIN)?;
    *cache = Some((token.clone(), Instant::now()));
    Ok(token)
}

pub(super) fn fetch_developer_token(origin: &str) -> Result<String> {
    let http = super::http_client(reqwest::redirect::Policy::default())?;
    let page = fetch_text(&http, &format!("{origin}/"))?;
    let script = script_path(&page).ok_or_else(|| anyhow!("apple music web script not found"))?;
    let source = fetch_text(&http, &format!("{origin}{script}"))?;
    find_token(&source).ok_or_else(|| anyhow!("apple music developer token not found"))
}

fn fetch_text(http: &Http, url: &str) -> Result<String> {
    let response = http
        .get(url)
        .send()
        .context("could not reach apple music")?;
    let status = response.status();
    if !status.is_success() {
        bail!("apple music web player returned status {status}");
    }
    response.text().context("apple music reply was interrupted")
}

fn script_path(page: &str) -> Option<&str> {
    page.match_indices(SCRIPT_PREFIX).find_map(|(start, _)| {
        let rest = &page[start + SCRIPT_PREFIX.len()..];
        let hash = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .filter(|end| *end > 0 && rest[*end..].starts_with(".js"))?;
        Some(&page[start..start + SCRIPT_PREFIX.len() + hash + ".js".len()])
    })
}

fn find_token(source: &str) -> Option<String> {
    let in_token = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    let mut rest = source;
    while let Some(start) = rest.find("eyJ") {
        let candidate = &rest[start..];
        let end = candidate
            .find(|c: char| !in_token(c))
            .unwrap_or(candidate.len());
        let candidate = &candidate[..end];
        if issuer(candidate).as_deref() == Some(ISSUER) {
            return Some(candidate.to_string());
        }
        rest = &rest[start + end..];
    }
    None
}

fn issuer(token: &str) -> Option<String> {
    let parts: Vec<&str> = token.split('.').collect();
    let [_, payload, _] = parts.as_slice() else {
        return None;
    };
    let claims: Value = serde_json::from_slice(&decode_base64url(payload)?).ok()?;
    claims.get("iss")?.as_str().map(str::to_string)
}

fn decode_base64url(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut buffer, mut bits) = (0u32, 0);
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}
