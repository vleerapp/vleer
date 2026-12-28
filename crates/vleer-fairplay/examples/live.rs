use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;
use vleer_fairplay::{NoPrompt, Prompt};

fn get_range(url: &str, start: u64, end: u64) -> Vec<u8> {
    let resp = ureq::get(url)
        .header("Range", &format!("bytes={start}-{end}"))
        .call()
        .unwrap();
    let mut r = resp.into_body();
    r.read_to_vec().unwrap()
}

fn get_text(url: &str) -> String {
    let resp = ureq::get(url).call().unwrap();
    let status = resp.status();
    let ctype = resp
        .headers()
        .get("content-type")
        .map(|v| v.to_str().unwrap_or("").to_string())
        .unwrap_or_default();
    let mut raw = Vec::new();
    resp.into_body().as_reader().read_to_end(&mut raw).unwrap();
    match String::from_utf8(raw.clone()) {
        Ok(text) => text,
        Err(_) => {
            eprintln!(
                "vleer-fp: non-utf8 response: status={status} type={ctype} len={} head={:02x?}",
                raw.len(),
                &raw[..raw.len().min(48)]
            );
            String::from_utf8_lossy(&raw).into_owned()
        }
    }
}

fn dir_of(url: &str) -> String {
    let cut = url.rfind('/').expect("url without a slash");
    url[..cut].to_string()
}

fn resolve(base: &str, rel: &str) -> String {
    if rel.starts_with("http") {
        rel.to_string()
    } else if rel.starts_with('/') {
        let origin_end = base[8..].find('/').map(|i| i + 8).unwrap_or(base.len());
        format!("{}{}", &base[..origin_end], rel)
    } else {
        format!("{base}{rel}")
    }
}

struct Segment {
    url: String,
    start: u64,
    len: u64,
    key: String,
}

fn main() {
    let base = std::path::PathBuf::from("/tmp/opencode/fp-test/data");
    let dir = vleer_fairplay::prepare(&base).expect("stage");
    let engine = vleer_fairplay::open(&dir, Arc::new(NoPrompt) as Arc<dyn Prompt>).expect("open");
    println!("signed_in: {}", engine.signed_in());

    let playlist_url = engine.playlist(1884145093).expect("playlist");
    let text = get_text(&playlist_url);
    let media = if text.contains("#EXT-X-STREAM-INF") {
        let mut want = false;
        let mut chosen = None;
        for line in text.lines() {
            if line.starts_with("#EXT-X-STREAM-INF:") {
                want = line.contains("alac");
            } else if want && !line.is_empty() && !line.starts_with('#') {
                chosen = Some(line.to_string());
                break;
            }
        }
        let chosen = chosen.expect("no alac variant");
        let variant_url = resolve(&format!("{}/", dir_of(&playlist_url)), &chosen);
        println!("variant: {variant_url}");
        get_text(&variant_url)
    } else {
        text
    };
    let media_base = format!("{}/", dir_of(&playlist_url));

    let mut init_url = String::new();
    let mut init_len = 0u64;
    let mut segments: Vec<Segment> = Vec::new();
    let mut key_uri = String::new();
    let mut pending: Option<(u64, u64)> = None;
    for line in media.lines() {
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            let u = rest
                .split("URI=\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap();
            init_url = resolve(&media_base, u);
            let br = rest
                .split("BYTERANGE=\"")
                .nth(1)
                .unwrap()
                .trim_end_matches('"');
            let (l, o) = br.split_once('@').unwrap();
            init_len = l.parse::<u64>().unwrap();
            assert_eq!(o, "0");
        } else if let Some(rest) = line.strip_prefix("#EXT-X-KEY:") {
            key_uri = rest
                .split("URI=\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap()
                .to_string();
        } else if let Some(rest) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            let (l, o) = rest.split_once('@').unwrap();
            pending = Some((o.parse::<u64>().unwrap(), l.parse::<u64>().unwrap()));
        } else if !line.is_empty() && !line.starts_with('#') {
            let (start, len) = pending.take().expect("segment without byterange");
            segments.push(Segment {
                url: resolve(&media_base, line),
                start,
                len,
                key: key_uri.clone(),
            });
        }
    }
    println!(
        "init {} bytes from {init_url}, {} segments",
        init_len,
        segments.len()
    );

    let mut keys: HashMap<String, vleer_fairplay::Key> = HashMap::new();
    for segment in &segments {
        if keys.contains_key(&segment.key) {
            continue;
        }
        let adam = if segment.key.contains("P000000000") {
            "0"
        } else {
            "1884145093"
        };
        let key = engine.key(adam, &segment.key).expect("key");
        println!("key for {adam}: ok");
        keys.insert(segment.key.clone(), key);
    }

    let init = get_range(&init_url, 0, init_len - 1);
    let init_clear = vleer_fairplay::clear_init(&init).expect("clear init");
    let mut clear_segments = Vec::new();
    let mut progressive = init_clear.clone();
    for (i, segment) in segments.iter().enumerate() {
        let mut raw = get_range(&segment.url, segment.start, segment.start + segment.len - 1);
        let key = &keys[&segment.key];
        engine.decrypt_segment(key, &mut raw).expect("decrypt");
        println!("segment {i}: {} bytes", raw.len());
        progressive.extend_from_slice(&raw);
        clear_segments.push(vleer_fairplay::rebuild_segment(&raw).expect("rebuild"));
    }

    let file = vleer_fairplay::defragment(&init_clear, &clear_segments).expect("defragment");
    let out = "/tmp/opencode/fp-test/out.mp4";
    std::fs::write(out, &file).unwrap();
    println!("wrote {out} ({} bytes)", file.len());

    let out = "/tmp/opencode/fp-test/progressive.mp4";
    std::fs::write(out, &progressive).unwrap();
    println!("wrote {out} ({} bytes)", progressive.len());
}
