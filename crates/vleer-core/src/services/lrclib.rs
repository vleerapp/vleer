use std::time::Duration;

use anyhow::{Result, anyhow};
use serde::Deserialize;
use ureq::Agent;

use crate::data::lyrics::has_words;

const API_ROOT: &str = "https://lrclib.net/api";
const USER_AGENT: &str = concat!(
    "vleer/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/vleerapp/vleer)"
);

const CLOSE_ENOUGH_SECS: u64 = 3;
const WAY_OFF_SECS: u64 = 10;
const SYNCED_SCORE: i64 = 200;
const WORDS_SCORE: i64 = 300;
const ALBUM_SCORE: i64 = 15;
const LYRICSFILE_MAX_BYTES: usize = 1 << 20;

pub struct LrclibQuery<'a> {
    pub title: &'a str,
    pub artists: &'a [String],
    pub album: Option<&'a str>,
    pub duration: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LrclibHit {
    pub synced: Option<String>,
    pub plain: Option<String>,
    pub instrumental: bool,
    pub words: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Track {
    id: Option<i64>,
    track_name: Option<String>,
    artist_name: Option<String>,
    album_name: Option<String>,
    duration: Option<f64>,
    instrumental: Option<bool>,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
    lyricsfile: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Lyricsfile {
    version: Option<String>,
    metadata: Option<LyricsfileMeta>,
    lines: Option<Vec<LyricsfileLine>>,
    plain: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LyricsfileMeta {
    instrumental: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct LyricsfileLine {
    text: String,
    start_ms: u64,
    end_ms: Option<u64>,
    words: Option<Vec<LyricsfileWord>>,
}

#[derive(Debug, Deserialize)]
struct LyricsfileWord {
    text: String,
    start_ms: u64,
    end_ms: Option<u64>,
}

fn stamp(ms: u64) -> String {
    format!("{:02}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

fn flat(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn lyricsfile_to_lrc(lines: &[LyricsfileLine]) -> String {
    let mut sorted: Vec<&LyricsfileLine> = lines.iter().collect();
    sorted.sort_by_key(|line| line.start_ms);
    let mut out = String::new();
    for line in sorted {
        out.push_str(&format!("[{}]", stamp(line.start_ms)));
        match line.words.as_deref().filter(|words| !words.is_empty()) {
            Some(words) => {
                for word in words {
                    out.push_str(&format!("<{}>{}", stamp(word.start_ms), flat(&word.text)));
                }
                if let Some(end) = words.last().and_then(|w| w.end_ms).or(line.end_ms) {
                    out.push_str(&format!("<{}>", stamp(end)));
                }
            }
            None => out.push_str(flat(&line.text).trim()),
        }
        out.push('\n');
    }
    out
}

fn parse_lyricsfile(raw: &str) -> Option<Lyricsfile> {
    if raw.len() > LYRICSFILE_MAX_BYTES {
        return None;
    }
    let file: Lyricsfile = serde_saphyr::from_str(raw).ok()?;
    (file.version.as_deref() == Some("1.0")).then_some(file)
}

impl Track {
    fn adopt_lyricsfile(&mut self) {
        let Some(file) = self.lyricsfile.as_deref().and_then(parse_lyricsfile) else {
            return;
        };
        if file.metadata.and_then(|m| m.instrumental) == Some(true) {
            self.instrumental = Some(true);
        }
        if let Some(lines) = file.lines.filter(|lines| !lines.is_empty()) {
            self.synced_lyrics = Some(lyricsfile_to_lrc(&lines));
        }
        if file.plain.as_deref().is_some_and(|p| !p.trim().is_empty()) {
            self.plain_lyrics = file.plain;
        }
    }

    fn has_lyrics(&self) -> bool {
        non_empty(&self.synced_lyrics).is_some()
            || non_empty(&self.plain_lyrics).is_some()
            || self.instrumental == Some(true)
    }

    fn is_synced(&self) -> bool {
        non_empty(&self.synced_lyrics).is_some()
    }

    fn into_hit(self, query: &LrclibQuery) -> LrclibHit {
        LrclibHit {
            words: timed_words(query, &self),
            synced: non_empty(&self.synced_lyrics).map(str::to_owned),
            plain: non_empty(&self.plain_lyrics).map(str::to_owned),
            instrumental: self.instrumental == Some(true),
        }
    }
}

fn non_empty(text: &Option<String>) -> Option<&str> {
    text.as_deref().map(str::trim).filter(|t| !t.is_empty())
}

#[derive(Clone)]
pub struct LrclibClient {
    agent: Agent,
}

gpui_global!(LrclibClient);

impl Default for LrclibClient {
    fn default() -> Self {
        Self::new()
    }
}

impl LrclibClient {
    pub fn new() -> Self {
        let agent: Agent = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(8)))
            .build()
            .into();
        Self { agent }
    }

    pub fn find(&self, query: &LrclibQuery) -> Result<Vec<LrclibHit>> {
        let Some(artist) = query.artists.first() else {
            return Ok(Vec::new());
        };

        let exact = self.get(query, artist)?.filter(Track::has_lyrics);
        if exact.as_ref().is_some_and(|t| timed_words(query, t)) {
            return Ok(exact.into_iter().map(|t| t.into_hit(query)).collect());
        }

        let found = match self.search(&[("track_name", query.title), ("artist_name", artist)]) {
            Ok(found) => found,
            Err(_) if exact.as_ref().is_some_and(Track::is_synced) => Vec::new(),
            Err(e) => return Err(e),
        };
        let mut ranked = rank(query, found);
        if !ranked.iter().any(Track::is_synced) {
            let text = format!("{} {}", query.title, artist);
            if let Ok(extra) = self.search(&[("q", text.as_str())]) {
                ranked.extend(rank(query, extra));
            }
        }
        ranked.extend(exact);

        let mut seen = std::collections::HashSet::new();
        ranked.retain(|track| track.id.is_none_or(|id| seen.insert(id)));
        ranked.sort_by_key(|track| std::cmp::Reverse(score(query, track)));
        Ok(ranked.into_iter().map(|t| t.into_hit(query)).collect())
    }

    fn get(&self, query: &LrclibQuery, artist: &str) -> Result<Option<Track>> {
        let mut request = self
            .agent
            .get(format!("{API_ROOT}/get"))
            .header("User-Agent", USER_AGENT)
            .query("track_name", query.title)
            .query("artist_name", artist);
        if let Some(album) = query.album {
            request = request.query("album_name", album);
        }
        if query.duration > 0 {
            request = request.query("duration", query.duration.to_string());
        }

        match request.call() {
            Ok(mut response) => response
                .body_mut()
                .read_json::<Track>()
                .map(|mut track| {
                    track.adopt_lyricsfile();
                    Some(track)
                })
                .map_err(|e| anyhow!("lrclib response parse failed: {e}")),
            Err(ureq::Error::StatusCode(404)) => Ok(None),
            Err(e) => Err(anyhow!("lrclib request failed: {e}")),
        }
    }

    fn search(&self, params: &[(&str, &str)]) -> Result<Vec<Track>> {
        let mut request = self
            .agent
            .get(format!("{API_ROOT}/search"))
            .header("User-Agent", USER_AGENT);
        for (key, value) in params {
            request = request.query(*key, *value);
        }
        let mut tracks: Vec<Track> = request
            .call()
            .map_err(|e| anyhow!("lrclib request failed: {e}"))?
            .body_mut()
            .read_json()
            .map_err(|e| anyhow!("lrclib response parse failed: {e}"))?;
        tracks.iter_mut().for_each(Track::adopt_lyricsfile);
        Ok(tracks)
    }
}

fn rank(query: &LrclibQuery, tracks: Vec<Track>) -> Vec<Track> {
    let mut ranked: Vec<Track> = tracks
        .into_iter()
        .filter(|track| track.has_lyrics() && matches(query, track))
        .collect();
    ranked.sort_by_key(|track| std::cmp::Reverse(score(query, track)));
    ranked
}

fn drift(query: &LrclibQuery, track: &Track) -> Option<u64> {
    let duration = track.duration?;
    (query.duration > 0).then(|| (duration.round() as i64).abs_diff(query.duration as i64))
}

fn timed_words(query: &LrclibQuery, track: &Track) -> bool {
    non_empty(&track.synced_lyrics).is_some_and(has_words)
        && drift(query, track).is_none_or(|d| d <= CLOSE_ENOUGH_SECS)
}

fn matches(query: &LrclibQuery, track: &Track) -> bool {
    let title = track.track_name.as_deref().unwrap_or_default();
    let artist = track.artist_name.as_deref().unwrap_or_default();
    alike(title, query.title)
        && query.artists.iter().any(|a| artists_alike(artist, a))
        && drift(query, track).is_none_or(|d| d <= WAY_OFF_SECS)
}

fn score(query: &LrclibQuery, track: &Track) -> i64 {
    let mut score = 0;
    if track.is_synced() {
        score += SYNCED_SCORE;
    }
    if timed_words(query, track) {
        score += WORDS_SCORE;
    }
    if let Some(d) = drift(query, track)
        && d <= CLOSE_ENOUGH_SECS
    {
        score += 100 - d as i64 * 10;
    }
    if let (Some(wanted), Some(named)) = (query.album, track.album_name.as_deref())
        && alike(wanted, named)
    {
        score += ALBUM_SCORE;
    }
    score
}

fn undecorated(text: &str) -> String {
    let text = text.split(" - ").next().unwrap_or(text);
    let mut depth = 0usize;
    text.chars()
        .filter(|c| match c {
            '(' | '[' => {
                depth += 1;
                false
            }
            ')' | ']' => {
                depth = depth.saturating_sub(1);
                false
            }
            _ => depth == 0,
        })
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn alike(left: &str, right: &str) -> bool {
    let (left, right) = (undecorated(left), undecorated(right));
    if left.is_empty() || right.is_empty() {
        return false;
    }
    if left == right {
        return true;
    }
    let (short, long) = if left.len() <= right.len() {
        (&left, &right)
    } else {
        (&right, &left)
    };
    long.contains(short.as_str()) && short.len() * 2 >= long.len()
}

fn artists_alike(left: &str, right: &str) -> bool {
    let names = |s: &str| {
        let mut text = s.to_lowercase();
        for joiner in [" feat. ", " feat ", " ft. ", " featuring ", " with ", " x "] {
            text = text.replace(joiner, ",");
        }
        text.split([',', '&', ';'])
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .collect::<Vec<_>>()
    };
    alike(left, right)
        || names(left)
            .iter()
            .any(|l| names(right).iter().any(|r| alike(l, r)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(title: &str, artist: &str, secs: f64, synced: bool) -> Track {
        Track {
            id: None,
            track_name: Some(title.into()),
            artist_name: Some(artist.into()),
            album_name: None,
            duration: Some(secs),
            instrumental: Some(false),
            plain_lyrics: Some("la".into()),
            synced_lyrics: synced.then(|| "[00:01.00] la".into()),
            lyricsfile: None,
        }
    }

    const WORD_SYNCED: &str = "version: '1.0'
metadata:
  title: 'Example'
  artist: 'Artist'
lines:
  - text: 'Hello world'
    start_ms: 1200
    end_ms: 2800
    words:
      - text: 'Hello '
        start_ms: 1200
        end_ms: 1900
      - text: 'world'
        start_ms: 1900
        end_ms: 2800
  - text: 'bye'
    start_ms: 65000
plain: |
  Hello world
  bye
";

    #[test]
    fn lyricsfile_becomes_word_synced_lrc() {
        let mut t = track("Jaded", "Spiritbox", 263.0, false);
        t.synced_lyrics = None;
        t.lyricsfile = Some(WORD_SYNCED.into());
        t.adopt_lyricsfile();
        assert_eq!(
            t.synced_lyrics.as_deref(),
            Some("[00:01.200]<00:01.200>Hello <00:01.900>world<00:02.800>\n[01:05.000]bye\n")
        );
        assert_eq!(t.plain_lyrics.as_deref(), Some("Hello world\nbye\n"));
    }

    #[test]
    fn lyricsfile_lines_are_sorted() {
        let file = parse_lyricsfile(
            "version: '1.0'\nlines:\n  - text: 'second'\n    start_ms: 2000\n  - text: 'first'\n    start_ms: 1000\n",
        )
        .unwrap();
        assert_eq!(
            lyricsfile_to_lrc(&file.lines.unwrap()),
            "[00:01.000]first\n[00:02.000]second\n"
        );
    }

    #[test]
    fn generated_lrc_preserves_word_and_end_timing() {
        let file = parse_lyricsfile(WORD_SYNCED).unwrap();
        let lines = crate::data::lyrics::parse_lrc(&lyricsfile_to_lrc(&file.lines.unwrap()));
        assert_eq!(lines[0].at, 1.2);
        assert_eq!(lines[0].text, "Hello world");
        assert_eq!(lines[0].words[0].at, 1.2);
        assert_eq!(lines[0].words[0].text, "Hello ");
        assert_eq!(lines[0].words[1].at, 1.9);
        assert_eq!(lines[0].words[1].text, "world");
        assert_eq!(lines[0].end, Some(2.8));
        assert!(
            lines
                .iter()
                .any(|line| line.at == 65.0 && line.text == "bye")
        );
    }

    #[test]
    fn malformed_or_unsupported_lyricsfiles_are_ignored() {
        assert!(parse_lyricsfile("not: [valid YAML").is_none());
        assert!(parse_lyricsfile("version: '2.0'\nlines: []\n").is_none());
    }

    #[test]
    fn oversized_lyricsfiles_are_rejected_before_parsing() {
        let raw = "x".repeat(LYRICSFILE_MAX_BYTES + 1);
        assert!(parse_lyricsfile(&raw).is_none());
    }

    #[test]
    fn lyricsfile_with_unknown_version_is_ignored() {
        let mut t = track("Jaded", "Spiritbox", 263.0, true);
        t.lyricsfile = Some(WORD_SYNCED.replace("'1.0'", "'2.0'"));
        t.adopt_lyricsfile();
        assert_eq!(t.synced_lyrics.as_deref(), Some("[00:01.00] la"));
    }

    #[test]
    fn lyricsfile_instrumental_flag_is_adopted() {
        let mut t = track("Jaded", "Spiritbox", 263.0, false);
        t.lyricsfile = Some(
            "version: '1.0'\nmetadata:\n  title: a\n  artist: b\n  instrumental: true\n".into(),
        );
        t.adopt_lyricsfile();
        assert_eq!(t.instrumental, Some(true));
    }

    fn query(artists: &[String]) -> LrclibQuery<'_> {
        LrclibQuery {
            title: "Jaded",
            artists,
            album: None,
            duration: 263,
        }
    }

    #[test]
    fn prefers_synced_and_close_duration() {
        let artists = vec!["Spiritbox".to_string()];
        let picked = rank(
            &query(&artists),
            vec![
                track("Jaded", "Spiritbox", 263.0, false),
                track("Jaded", "Spiritbox", 265.0, true),
            ],
        );
        assert!(picked[0].synced_lyrics.is_some());
    }

    #[test]
    fn prefers_word_timing_unless_the_length_is_off() {
        let artists = vec!["Spiritbox".to_string()];
        let worded = |secs: f64| {
            let mut t = track("Jaded", "Spiritbox", secs, false);
            t.lyricsfile = Some(WORD_SYNCED.into());
            t.adopt_lyricsfile();
            t
        };
        let lined = || track("Jaded", "Spiritbox", 263.0, true);

        let close = rank(&query(&artists), vec![lined(), worded(265.0)]);
        assert!(timed_words(&query(&artists), &close[0]));

        let off = rank(&query(&artists), vec![worded(270.0), lined()]);
        assert_eq!(off[0].duration, Some(263.0));
    }

    #[test]
    fn rejects_wrong_artist_and_far_duration() {
        let artists = vec!["Spiritbox".to_string()];
        let picked = rank(
            &query(&artists),
            vec![
                track("Jaded", "Someone Else", 263.0, true),
                track("Jaded", "Spiritbox", 300.0, true),
            ],
        );
        assert!(picked.is_empty());
    }

    #[test]
    fn decorations_are_ignored() {
        assert!(alike("Jaded (Remastered)", "Jaded"));
        assert!(alike("Jaded - Live", "jaded"));
        assert!(!alike("Jad", "Jaded Heart"));
    }

    #[test]
    fn feat_credits_split_into_separate_artists() {
        assert!(artists_alike("Luude Feat. Colin Hay", "Colin Hay"));
        assert!(artists_alike("Luude feat. Colin Hay", "Luude"));
        assert!(!artists_alike("Luude Feat. Colin Hay", "Someone Else"));
    }

    #[test]
    fn any_artist_of_a_collab_matches() {
        assert!(artists_alike("Spiritbox & Foo", "Spiritbox"));
    }
}
