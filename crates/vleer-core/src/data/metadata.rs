use anyhow::{Context, Result};
use image::{DynamicImage, GenericImageView, imageops::FilterType, load_from_memory};
use lofty::ape::ApeTag;
use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::id3::v2::{Frame, Id3v2Tag};
use lofty::mp4::{AtomData, AtomIdent, Ilst, Mp4Codec, Mp4File};
use lofty::ogg::tag::VorbisComments;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::probe::Probe;
use lofty::properties::FileProperties;
use lofty::tag::{Accessor, ItemKey, ItemValue, Tag, TagExt, TagItem, TagType};
use rodio::Decoder;
use rodio::decoder::DecoderBuilder;
use std::cell::RefCell;
use std::fs::File;
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;
use symphonia_adapter_libopus::OpusDecoder;

use crate::data::fingerprint::audio_fingerprint;
use crate::data::models::{AudioFormat, Cuid};

const PROBE_BUFFER_CAPACITY: usize = 64 * 1024;

const BLOCK_SIZE: usize = 256 * 1024;
const MAX_BLOCKS: usize = 2;

struct BlockCache {
    file: File,
    len: u64,
    blocks: Vec<(u64, Vec<u8>)>,
}

impl BlockCache {
    fn open(path: &Path) -> Result<Rc<RefCell<Self>>> {
        let file = File::open(path).with_context(|| format!("Failed to open {:?}", path))?;
        let len = file
            .metadata()
            .with_context(|| format!("Failed to stat {:?}", path))?
            .len();
        Ok(Rc::new(RefCell::new(Self {
            file,
            len,
            blocks: Vec::new(),
        })))
    }

    fn reader(cache: &Rc<RefCell<Self>>) -> BlockCacheReader {
        let len = cache.borrow().len;
        BlockCacheReader {
            cache: cache.clone(),
            len,
            pos: 0,
        }
    }

    fn read_at(&mut self, pos: u64, buf: &mut [u8]) -> io::Result<usize> {
        if pos >= self.len {
            return Ok(0);
        }

        let idx = self
            .blocks
            .iter()
            .position(|(start, block)| pos >= *start && pos < *start + block.len() as u64);

        let idx = match idx {
            Some(idx) => idx,
            None => {
                let want = (BLOCK_SIZE as u64).min(self.len - pos) as usize;
                self.file.seek(SeekFrom::Start(pos))?;
                let mut block = vec![0u8; want];
                self.file.read_exact(&mut block)?;
                if self.blocks.len() >= MAX_BLOCKS {
                    self.blocks.remove(0);
                }
                self.blocks.push((pos, block));
                self.blocks.len() - 1
            }
        };

        let (start, block) = &self.blocks[idx];
        let offset = (pos - start) as usize;
        let n = (block.len() - offset).min(buf.len());
        buf[..n].copy_from_slice(&block[offset..offset + n]);
        Ok(n)
    }
}

struct BlockCacheReader {
    cache: Rc<RefCell<BlockCache>>,
    len: u64,
    pos: u64,
}

impl Read for BlockCacheReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.cache.borrow_mut().read_at(self.pos, buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for BlockCacheReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let new_pos = match pos {
            SeekFrom::Start(p) => p as i64,
            SeekFrom::End(p) => self.len as i64 + p,
            SeekFrom::Current(p) => self.pos as i64 + p,
        };
        if new_pos < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before start of file",
            ));
        }
        self.pos = new_pos as u64;
        Ok(self.pos)
    }
}

const COVER_SIZE: u32 = 512;
const JPEG_QUALITY: u8 = 70;

#[derive(Debug, Clone, Default)]
pub struct AudioMetadata {
    pub title: Option<String>,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track_number: Option<u32>,
    pub year: Option<i32>,
    pub duration: Duration,
    pub genres: Vec<String>,
    pub lufs: Option<f32>,
    pub isrc: Option<String>,
    pub upc: Option<String>,
    pub omm_song_id: Option<String>,
    pub omm_album_id: Option<String>,
    pub omm_artist_id: Option<String>,
    pub format: Option<AudioFormat>,
    pub disc_number: Option<u32>,
    pub mbid: Option<String>,
}

pub fn normalize_omm_id(raw: &str) -> Option<String> {
    let digits = raw.trim();
    ((1..=18).contains(&digits.len())
        && !digits.starts_with('0')
        && digits.bytes().all(|b| b.is_ascii_digit()))
    .then(|| digits.to_string())
}

fn custom_fields<const N: usize>(tag: &Tag, names: [&str; N]) -> [Option<String>; N] {
    if !tag.has_format_specific_items() {
        return [const { None }; N];
    }
    let lookup = |find: &dyn Fn(&str) -> Option<String>| names.map(find);
    match tag.tag_type() {
        TagType::VorbisComments => {
            let comments = VorbisComments::from(tag.clone());
            lookup(&|name| comments.get(name).map(str::to_string))
        }
        TagType::Id3v2 => {
            let id3 = Id3v2Tag::from(tag.clone());
            lookup(&|name| {
                (&id3).into_iter().find_map(|frame| match frame {
                    Frame::UserText(text) if text.description.eq_ignore_ascii_case(name) => {
                        Some(text.content.to_string())
                    }
                    _ => None,
                })
            })
        }
        TagType::Mp4Ilst => {
            let ilst = Ilst::from(tag.clone());
            lookup(&|name| {
                let ident = AtomIdent::Freeform {
                    mean: "com.apple.iTunes".into(),
                    name: name.into(),
                };
                ilst.get(&ident)?.data().find_map(|data| match data {
                    AtomData::UTF8(text) | AtomData::UTF16(text) => Some(text.clone()),
                    _ => None,
                })
            })
        }
        TagType::Ape => {
            let ape = ApeTag::from(tag.clone());
            lookup(&|name| ape.get(name)?.text_values()?.next().map(str::to_string))
        }
        _ => [const { None }; N],
    }
}

pub fn normalize_isrc(raw: &str) -> Option<String> {
    let code: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_uppercase();
    let valid = code.len() == 12
        && code[..2].chars().all(|c| c.is_ascii_alphabetic())
        && code[2..5].chars().all(|c| c.is_ascii_alphanumeric())
        && code[5..].chars().all(|c| c.is_ascii_digit());
    valid.then_some(code)
}

pub fn normalize_upc(raw: &str) -> Option<String> {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    ((8..=14).contains(&digits.len()) && digits.chars().any(|c| c != '0')).then_some(digits)
}

fn clean_name(value: &str) -> Option<String> {
    let name = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let name = name.trim_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '/' | '&'));
    let unmatched_close = |close: char, open: char| {
        name.ends_with(close) && name.matches(open).count() < name.matches(close).count()
    };
    let name = if unmatched_close(')', '(') || unmatched_close(']', '[') {
        &name[..name.len() - 1]
    } else {
        name
    };
    (!name.is_empty()).then(|| name.to_string())
}

fn unique_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    names
        .into_iter()
        .filter_map(clean_name)
        .filter(|name| seen.insert(name.to_lowercase()))
        .collect()
}

fn split_on(part: &str, delimiter: &str, rejoin_the: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for piece in part
        .split(delimiter)
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        match (rejoin_the, out.last_mut()) {
            (Some(joiner), Some(last)) if piece.to_lowercase().starts_with("the ") => {
                last.push_str(joiner);
                last.push_str(piece);
            }
            _ => out.push(piece.to_string()),
        }
    }
    out
}

fn split_credit(credit: &str) -> Vec<String> {
    let credit = credit.replace('\0', ";");
    let words: Vec<&str> = credit.split_whitespace().collect();
    let mut parts: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for (i, word) in words.iter().enumerate() {
        let marker = word.trim_start_matches(['(', '[']).to_lowercase();
        let featuring = matches!(
            marker.as_str(),
            "feat." | "feat" | "ft." | "ft" | "featuring"
        );
        let crossover = matches!(*word, "x" | "×") && i > 0 && i + 1 < words.len();
        if featuring || crossover {
            parts.push(current.join(" "));
            current.clear();
        } else {
            current.push(word);
        }
    }
    parts.push(current.join(" "));

    for (delimiter, rejoin_the) in [
        (";", None),
        (" / ", None),
        (",", Some(", ")),
        (" & ", Some(" & ")),
    ] {
        parts = parts
            .iter()
            .flat_map(|part| split_on(part, delimiter, rejoin_the))
            .collect();
    }
    parts
}

fn extract_artists(tag: &Tag) -> Vec<String> {
    let split_list = |values: &[&str]| {
        unique_names(
            values
                .iter()
                .flat_map(|value| value.split(['\0', ';']).collect::<Vec<_>>()),
        )
    };

    let listed: Vec<&str> = tag.get_strings(ItemKey::TrackArtists).collect();
    let credited: Vec<&str> = tag.get_strings(ItemKey::TrackArtist).collect();

    let names = split_list(&listed);
    if !names.is_empty() {
        return names;
    }
    match credited.as_slice() {
        [] => Vec::new(),
        [credit] => {
            let names = split_credit(credit);
            unique_names(names.iter().map(String::as_str))
        }
        many => split_list(many),
    }
}

fn extract_metadata_from_tag(tag: Option<&Tag>, duration: Duration) -> AudioMetadata {
    let (title, artists, album, album_artist, genres, year, track_number, lufs, isrc, upc, omm_ids) =
        if let Some(tag) = tag {
            let title = tag.title().map(|s| s.to_string());
            let artists = extract_artists(tag);
            let album = tag.album().map(|s| s.to_string());
            let album_artist = tag.get_string(ItemKey::AlbumArtist).and_then(clean_name);
            let genres = tag
                .genre()
                .map(|s| {
                    s.split([',', ';', '/'])
                        .map(|g| g.trim().to_string())
                        .filter(|g| !g.is_empty())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let year = tag.date().map(|d| d.year as i32);
            let track_number = tag.track();

            let lufs = tag.get_string(ItemKey::ReplayGainTrackGain).and_then(|s| {
                s.trim_end_matches(" dB")
                    .parse::<f32>()
                    .ok()
                    .map(|gain| -18.0 - (gain))
            });

            let isrc = tag.get_string(ItemKey::Isrc).and_then(normalize_isrc);
            let upc = tag.get_string(ItemKey::Barcode).and_then(normalize_upc);
            let [song, album_id, artist] =
                custom_fields(tag, ["OMM_SONG_ID", "OMM_ALBUM_ID", "OMM_ARTIST_ID"]);
            let omm_ids = (
                song.and_then(|raw| normalize_omm_id(&raw)),
                album_id.and_then(|raw| normalize_omm_id(&raw)),
                artist.and_then(|raw| normalize_omm_id(&raw)),
            );

            (
                title,
                artists,
                album,
                album_artist,
                genres,
                year,
                track_number,
                lufs,
                isrc,
                upc,
                omm_ids,
            )
        } else {
            (
                None,
                vec![],
                None,
                None,
                vec![],
                None,
                None,
                None,
                None,
                None,
                (None, None, None),
            )
        };

    AudioMetadata {
        title,
        artists,
        album,
        album_artist,
        genres,
        year,
        track_number,
        duration,
        lufs,
        isrc,
        upc,
        omm_song_id: omm_ids.0,
        omm_album_id: omm_ids.1,
        omm_artist_id: omm_ids.2,
        format: None,
        disc_number: tag.and_then(|tag| tag.disk()),
        mbid: tag
            .and_then(|tag| tag.get_string(ItemKey::MusicBrainzRecordingId))
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string),
    }
}

pub fn image_id_for(bytes: &[u8]) -> String {
    Cuid::for_image(bytes).into_string()
}

fn open_probe(path: &Path) -> Result<Probe<BufReader<File>>> {
    let file = File::open(path).with_context(|| format!("Failed to open {:?}", path))?;
    let reader = BufReader::with_capacity(PROBE_BUFFER_CAPACITY, file);
    Ok(Probe::new(reader))
}

fn audio_format(
    cache: &Rc<RefCell<BlockCache>>,
    file_type: FileType,
    properties: &FileProperties,
) -> AudioFormat {
    let codec = match file_type {
        FileType::Aac => "aac",
        FileType::Aiff => "aiff",
        FileType::Ape => "ape",
        FileType::Flac => "flac",
        FileType::Mpeg => "mp3",
        FileType::Mp4 => mp4_codec(cache),
        FileType::Mpc => "musepack",
        FileType::Opus => "opus",
        FileType::Vorbis => "vorbis",
        FileType::Speex => "speex",
        FileType::Wav => "wav",
        FileType::WavPack => "wavpack",
        _ => "unknown",
    };
    let bitrate = properties
        .audio_bitrate()
        .or_else(|| properties.overall_bitrate())
        .filter(|kbps| *kbps > 0)
        .and_then(|kbps| i32::try_from(kbps).ok());
    AudioFormat { codec, bitrate }
}

fn mp4_codec(cache: &Rc<RefCell<BlockCache>>) -> &'static str {
    let file = Mp4File::read_from(
        &mut BlockCache::reader(cache),
        ParseOptions::new().read_tags(false),
    );
    match file.ok().and_then(|file| file.properties().codec()) {
        Some(Mp4Codec::AAC) => "aac",
        Some(Mp4Codec::ALAC) => "alac",
        Some(Mp4Codec::MP3) => "mp3",
        Some(Mp4Codec::FLAC) => "flac",
        _ => "unknown",
    }
}

pub fn read_audio_format(path: &Path) -> Result<AudioFormat> {
    let cache = BlockCache::open(path)?;
    let probe = Probe::new(BlockCache::reader(&cache))
        .guess_file_type()?
        .options(ParseOptions::new().read_tags(false));
    let file_type = probe.file_type().context("unknown file type")?;
    let tagged_file = probe.read()?;
    Ok(audio_format(&cache, file_type, tagged_file.properties()))
}

pub fn read_track(path: &Path) -> Result<(AudioMetadata, String)> {
    let cache = BlockCache::open(path)?;

    let tagged_file = Probe::new(BlockCache::reader(&cache))
        .guess_file_type()?
        .options(ParseOptions::new().read_cover_art(false))
        .read()?;

    let duration = tagged_file.properties().duration();
    let tag = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag());

    let mut metadata = extract_metadata_from_tag(tag, duration);
    metadata.format = Some(audio_format(
        &cache,
        tagged_file.file_type(),
        tagged_file.properties(),
    ));
    let audio_hash = audio_fingerprint(&mut BlockCache::reader(&cache))
        .with_context(|| format!("Failed to fingerprint {:?}", path))?;
    Ok((metadata, audio_hash))
}

const ARTIST_PICTURES: &[PictureType] = &[
    PictureType::LeadArtist,
    PictureType::Artist,
    PictureType::Band,
];

#[derive(Default)]
pub(crate) struct TagImages {
    pub cover: Option<Vec<u8>>,
    pub artist: Option<Vec<u8>>,
}

pub(crate) fn read_tag_images(path: &Path) -> Result<TagImages> {
    let tagged_file = open_probe(path)?
        .guess_file_type()?
        .options(ParseOptions::new().read_properties(false))
        .read()?;

    let Some(tag) = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag())
    else {
        return Ok(TagImages::default());
    };

    let pictures: Vec<_> = tag
        .pictures()
        .iter()
        .filter(|picture| !picture.data().is_empty())
        .collect();

    let cover = pictures
        .iter()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| {
            pictures
                .iter()
                .find(|p| !ARTIST_PICTURES.contains(&p.pic_type()))
        })
        .map(|picture| picture.data().to_vec());

    let artist = ARTIST_PICTURES
        .iter()
        .find_map(|kind| pictures.iter().find(|p| p.pic_type() == *kind))
        .map(|picture| picture.data().to_vec());

    Ok(TagImages { cover, artist })
}

pub fn write_download_metadata(
    db: &crate::data::db::Database,
    song_id: &Cuid,
    path: &Path,
    full_cover: Option<Vec<u8>>,
) -> Result<()> {
    let Some(song) = db.get_song(song_id)? else {
        return Ok(());
    };
    let album = song
        .album_id
        .as_ref()
        .and_then(|id| db.get_album(id).ok().flatten());
    let tagged = open_probe(path)?
        .guess_file_type()?
        .options(ParseOptions::new().read_properties(false))
        .read()?;
    let mut tag = tagged
        .primary_tag()
        .or_else(|| tagged.first_tag())
        .cloned()
        .unwrap_or_else(|| Tag::new(tagged.primary_tag_type()));
    write_field(&mut tag, ItemKey::TrackTitle, &song.title);
    let artists = if song.artists.is_empty() {
        None
    } else {
        Some(song.artists.clone())
    };
    let album_artists = album
        .as_ref()
        .map(|album| album.artists.clone())
        .filter(|artists| !artists.is_empty())
        .or_else(|| artists.clone());
    write_people(
        &mut tag,
        ItemKey::TrackArtist,
        ItemKey::TrackArtists,
        artists,
    );
    write_people(
        &mut tag,
        ItemKey::AlbumArtist,
        ItemKey::AlbumArtists,
        album_artists,
    );
    if let Some(album) = &album {
        write_field(&mut tag, ItemKey::AlbumTitle, &album.title);
        if let Some(upc) = &album.upc {
            write_field(&mut tag, ItemKey::Barcode, upc);
        }
    }
    if !song.genres.is_empty() {
        write_field(&mut tag, ItemKey::Genre, &song.genres.join("; "));
    }
    if let Some(date) = song.date.as_deref() {
        let year: String = date.chars().take(4).collect();
        if year.len() == 4 && year.chars().all(|c| c.is_ascii_digit()) {
            write_field(&mut tag, ItemKey::Year, &year);
            let stamp: String = date
                .chars()
                .take(10)
                .take_while(|c| c.is_ascii_digit() || *c == '-')
                .collect();
            if stamp.len() == 10 {
                write_field(&mut tag, ItemKey::RecordingDate, &stamp);
            }
        }
    }
    if let Some(track) = song.track_number {
        tag.set_track(track.max(0) as u32);
    }
    if song.duration > 0 {
        tag.insert_text(ItemKey::Length, song.duration.to_string());
    }
    if let Some(isrc) = &song.isrc {
        write_field(&mut tag, ItemKey::Isrc, isrc);
    }

    let image_id = song
        .image_id
        .clone()
        .or_else(|| album.as_ref().and_then(|album| album.image_id.clone()));
    let stored_cover = || {
        image_id
            .as_deref()
            .and_then(|id| db.get_image(id).ok().flatten())
            .map(|image| image.data)
            .filter(|data| !data.is_empty())
    };
    let picture = full_cover
        .and_then(|bytes| cover_picture(bytes).ok())
        .or_else(|| stored_cover().and_then(|bytes| cover_picture(bytes).ok()));
    if let Some(picture) = picture {
        tag.set_picture(0, picture);
    }

    let stored = |db: &crate::data::db::Database| {
        db.get_lyrics(song_id, 0)
            .ok()
            .flatten()
            .filter(|stored| !stored.source.ends_with("none"))
            .map(|stored| stored.content)
            .filter(|content| !content.is_empty())
    };
    let lyrics = stored(db).or_else(|| {
        let _ =
            crate::data::lyrics::resolve(db, &crate::services::lrclib::LrclibClient::new(), &song);
        stored(db)
    });
    if let Some(lyrics) = lyrics
        && !tag.insert_text(ItemKey::Lyrics, lyrics.clone())
    {
        tag.insert_text(ItemKey::UnsyncLyrics, lyrics);
    }

    tag.save_to_path(path, WriteOptions::default())?;
    Ok(())
}

fn cover_picture(bytes: Vec<u8>) -> Result<Picture> {
    let (bytes, mime) = if bytes.starts_with(b"\x89PNG") {
        (bytes, MimeType::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        (bytes, MimeType::Jpeg)
    } else {
        let mut buffer = Cursor::new(Vec::new());
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buffer, 92);
        load_from_memory(&bytes)?
            .write_with_encoder(encoder)
            .context("Failed to encode image as JPEG")?;
        (buffer.into_inner(), MimeType::Jpeg)
    };
    Ok(Picture::unchecked(bytes)
        .pic_type(PictureType::CoverFront)
        .mime_type(mime)
        .build())
}

fn write_field(tag: &mut Tag, key: ItemKey, value: &str) {
    tag.insert_text(key, value.to_string());
}

fn write_people(tag: &mut Tag, single: ItemKey, listed: ItemKey, names: Option<Vec<String>>) {
    let Some(names) = names else {
        return;
    };
    tag.insert_text(single, names.join("; "));
    tag.remove_key(listed);
    for name in names {
        tag.push(TagItem::new(listed, ItemValue::Text(name)));
    }
}

pub(crate) fn encode_cover(bytes: &[u8]) -> Result<Vec<u8>> {
    convert_to_jpeg(load_from_memory(bytes)?)
}

pub(crate) fn convert_to_jpeg(img: DynamicImage) -> Result<Vec<u8>> {
    let (w, h) = img.dimensions();
    let resized = if w > COVER_SIZE || h > COVER_SIZE {
        img.resize(COVER_SIZE, COVER_SIZE, FilterType::CatmullRom)
    } else {
        img
    };

    let mut buffer = Cursor::new(Vec::new());
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buffer, JPEG_QUALITY);

    resized
        .write_with_encoder(encoder)
        .context("Failed to encode image as JPEG")?;

    Ok(buffer.into_inner())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    at: u64,
    source: Option<u64>,
    len: u64,
}

#[derive(Clone, Debug)]
pub struct SeekMap {
    spans: Vec<Span>,
    frames_start: u64,
    len: u64,
}

impl SeekMap {
    fn source_of(&self, position: u64) -> u64 {
        let span = self
            .spans
            .iter()
            .rev()
            .find(|span| span.source.is_some() && span.at <= position)
            .or_else(|| self.spans.iter().find(|span| span.source.is_some()));
        match span {
            Some(Span {
                at,
                source: Some(source),
                len,
            }) => source + position.saturating_sub(*at).min(*len),
            _ => position,
        }
    }

    pub fn probe_ranges(&self, fraction: f64) -> Vec<(u64, u64)> {
        const PROBE: u64 = 16 * 1024;
        const WINDOW: u64 = 768 * 1024;
        let fraction = fraction.clamp(0.0, 1.0);
        let mut low = self.frames_start;
        let mut high = self.len;
        let estimate = low + ((high - low) as f64 * fraction) as u64;
        let mut ranges = Vec::new();
        while high - low > WINDOW {
            let middle = (low + high) / 2;
            ranges.push((middle, middle + PROBE));
            if estimate < middle {
                high = middle;
            } else {
                low = middle;
            }
        }
        ranges.push((low.saturating_sub(PROBE), (high + PROBE).min(self.len)));
        ranges
            .into_iter()
            .map(|(from, to)| {
                (
                    self.source_of(from),
                    self.source_of(to.min(self.len.saturating_sub(1))),
                )
            })
            .collect()
    }
}

pub struct Spliced<R> {
    inner: R,
    spans: Vec<Span>,
    memory: Vec<u8>,
    len: u64,
    position: u64,
    inner_position: Option<u64>,
}

impl<R: Read + Seek> Spliced<R> {
    fn new(inner: R, pieces: Vec<Piece>) -> Self {
        let mut spans = Vec::with_capacity(pieces.len());
        let mut memory = Vec::new();
        let mut at = 0;
        for piece in pieces {
            let span = match piece {
                Piece::Bytes(bytes) => {
                    let span = Span {
                        at,
                        source: None,
                        len: bytes.len() as u64,
                    };
                    memory.extend_from_slice(&bytes);
                    span
                }
                Piece::Source { from, len } => Span {
                    at,
                    source: Some(from),
                    len,
                },
            };
            at += span.len;
            spans.push(span);
        }
        Self {
            inner,
            spans,
            memory,
            len: at,
            position: 0,
            inner_position: None,
        }
    }

    fn map(&self, frames_start: u64) -> SeekMap {
        SeekMap {
            spans: self.spans.clone(),
            frames_start,
            len: self.len,
        }
    }

    fn memory_offset(&self, index: usize) -> u64 {
        self.spans[..index]
            .iter()
            .filter(|span| span.source.is_none())
            .map(|span| span.len)
            .sum()
    }
}

impl<R: Read + Seek> Read for Spliced<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.position >= self.len {
            return Ok(0);
        }
        let Some(index) = self
            .spans
            .iter()
            .position(|span| self.position < span.at + span.len)
        else {
            return Ok(0);
        };
        let span = self.spans[index];
        let inside = self.position - span.at;
        let wanted = (buf.len() as u64).min(span.len - inside) as usize;
        let got = match span.source {
            None => {
                let start = (self.memory_offset(index) + inside) as usize;
                buf[..wanted].copy_from_slice(&self.memory[start..start + wanted]);
                wanted
            }
            Some(source) => {
                let target = source + inside;
                if self.inner_position != Some(target) {
                    self.inner.seek(SeekFrom::Start(target))?;
                }
                let got = self.inner.read(&mut buf[..wanted])?;
                self.inner_position = Some(target + got as u64);
                got
            }
        };
        self.position += got as u64;
        Ok(got)
    }
}

impl<R: Read + Seek> Seek for Spliced<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::End(offset) => self.len as i128 + offset as i128,
            SeekFrom::Current(offset) => self.position as i128 + offset as i128,
        };
        if target < 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.position = (target as u64).min(self.len);
        Ok(self.position)
    }
}

enum Piece {
    Bytes(Vec<u8>),
    Source { from: u64, len: u64 },
}

const FLAC_STREAMINFO: u8 = 0;
const FLAC_SEEKTABLE: u8 = 3;

fn flac_pieces<R: Read + Seek>(
    file: &mut R,
    start: u64,
    file_len: u64,
) -> io::Result<Option<(Vec<Piece>, u64)>> {
    let mut magic = [0u8; 4];
    file.seek(SeekFrom::Start(start))?;
    if file.read_exact(&mut magic).is_err() || &magic != b"fLaC" {
        return Ok(None);
    }
    let mut kept = Vec::new();
    let mut position = start + 4;
    for _ in 0..128 {
        let mut header = [0u8; 4];
        file.seek(SeekFrom::Start(position))?;
        if file.read_exact(&mut header).is_err() {
            return Ok(None);
        }
        let last = header[0] & 0x80 != 0;
        let kind = header[0] & 0x7f;
        let len = u64::from(header[1]) << 16 | u64::from(header[2]) << 8 | u64::from(header[3]);
        if matches!(kind, FLAC_STREAMINFO | FLAC_SEEKTABLE) {
            kept.push((kind, position + 4, len));
        }
        position += 4 + len;
        if position > file_len {
            return Ok(None);
        }
        if last {
            if kept
                .first()
                .is_none_or(|(kind, _, _)| *kind != FLAC_STREAMINFO)
            {
                return Ok(None);
            }
            let mut pieces = vec![Piece::Bytes(b"fLaC".to_vec())];
            let count = kept.len();
            let mut frames_start = 4;
            for (index, (kind, body, len)) in kept.into_iter().enumerate() {
                let flag = if index + 1 == count { 0x80 } else { 0 };
                pieces.push(Piece::Bytes(vec![
                    flag | kind,
                    (len >> 16) as u8,
                    (len >> 8) as u8,
                    len as u8,
                ]));
                pieces.push(Piece::Source { from: body, len });
                frames_start += 4 + len;
            }
            pieces.push(Piece::Source {
                from: position,
                len: file_len - position,
            });
            return Ok(Some((pieces, frames_start)));
        }
    }
    Ok(None)
}

pub enum MediaReader {
    File(BufReader<File>),
    Remote(crate::data::streaming::RemoteReader),
}

impl Read for MediaReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::File(reader) => reader.read(buf),
            Self::Remote(reader) => reader.read(buf),
        }
    }
}

impl Seek for MediaReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match self {
            Self::File(reader) => reader.seek(to),
            Self::Remote(reader) => reader.seek(to),
        }
    }
}

fn id3v2_len<R: Read + Seek>(file: &mut R, file_len: u64) -> std::io::Result<u64> {
    let mut start = 0u64;
    loop {
        let mut header = [0u8; 10];
        file.seek(SeekFrom::Start(start))?;
        if file.read_exact(&mut header).is_err() || &header[..3] != b"ID3" {
            return Ok(start);
        }
        let size = header[6..10]
            .iter()
            .fold(0u64, |acc, byte| (acc << 7) | u64::from(byte & 0x7f));
        let footer = if header[5] & 0x10 != 0 { 10 } else { 0 };
        let next = start + 10 + size + footer;
        if next >= file_len {
            return Ok(start);
        }
        start = next;
    }
}

fn empty_info_frame_len<R: Read + Seek>(file: &mut R, start: u64) -> std::io::Result<u64> {
    const MPEG1_KBPS: [u64; 14] = [
        32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ];
    const MPEG2_KBPS: [u64; 14] = [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    const SAMPLE_RATES: [u64; 3] = [44_100, 48_000, 32_000];
    let mut frame = [0u8; 48];
    file.seek(SeekFrom::Start(start))?;
    if file.read_exact(&mut frame).is_err() {
        return Ok(0);
    }
    let version = (frame[1] >> 3) & 3;
    let layer = (frame[1] >> 1) & 3;
    if frame[0] != 0xFF || frame[1] & 0xE0 != 0xE0 || version == 1 || layer != 1 {
        return Ok(0);
    }
    let mpeg1 = version == 3;
    let kbps_table = if mpeg1 { MPEG1_KBPS } else { MPEG2_KBPS };
    let kbps = usize::from(frame[2] >> 4)
        .checked_sub(1)
        .and_then(|index| kbps_table.get(index));
    let sample_rate = SAMPLE_RATES.get(usize::from((frame[2] >> 2) & 3));
    let (Some(kbps), Some(sample_rate)) = (kbps, sample_rate) else {
        return Ok(0);
    };
    let mono = frame[3] >> 6 == 3;
    let tag = 4 + match (mpeg1, mono) {
        (true, false) => 32,
        (true, true) | (false, false) => 17,
        (false, true) => 9,
    };
    let is_info = matches!(&frame[tag..tag + 4], b"Info" | b"Xing");
    let has_count = frame[tag + 7] & 1 != 0;
    if !is_info || !has_count || frame[tag + 8..tag + 12] != [0; 4] {
        return Ok(0);
    }
    let sample_rate = match version {
        3 => *sample_rate,
        2 => sample_rate / 2,
        _ => sample_rate / 4,
    };
    let slots = if mpeg1 { 144 } else { 72 };
    Ok(slots * kbps * 1000 / sample_rate + u64::from((frame[2] >> 1) & 1))
}

pub type MediaDecoder = Decoder<Spliced<MediaReader>>;

pub fn open_decoder(path: &str) -> Result<MediaDecoder> {
    let file = File::open(path).with_context(|| format!("open {path}"))?;
    let file_len = file.metadata()?.len();
    decoder_for(MediaReader::File(BufReader::new(file)), file_len, false)
        .map(|(decoder, _)| decoder)
}

pub fn file_bit_depth(path: &str) -> Option<u8> {
    let probe = Probe::new(BufReader::new(File::open(path).ok()?))
        .guess_file_type()
        .ok()?
        .options(ParseOptions::new().read_tags(false).read_cover_art(false));
    let lossless = matches!(
        probe.file_type()?,
        FileType::Flac
            | FileType::Mp4
            | FileType::Wav
            | FileType::Aiff
            | FileType::Ape
            | FileType::WavPack
    );
    if !lossless {
        return None;
    }
    probe
        .read()
        .ok()?
        .properties()
        .bit_depth()
        .filter(|bits| *bits > 0)
}

pub fn remote_bit_depth(mut reader: crate::data::streaming::RemoteReader) -> Option<u8> {
    let len = reader.len();
    let start = id3v2_len(&mut reader, len).ok()?;
    reader.seek(SeekFrom::Start(start)).ok()?;
    let mut header = Vec::new();
    reader
        .take(crate::data::streaming::BLOCK)
        .read_to_end(&mut header)
        .ok()?;
    header_bit_depth(&header)
}

fn header_bit_depth(header: &[u8]) -> Option<u8> {
    let after = |tag: &[u8], offset: usize| {
        let at = header.windows(tag.len()).position(|window| window == tag)?;
        header.get(at + offset).copied()
    };
    let bits = if header.starts_with(b"fLaC") {
        ((header.get(20)? & 1) << 4 | header.get(21)? >> 4) + 1
    } else if header.starts_with(b"RIFF") {
        after(b"fmt ", 22)?
    } else {
        after(b"\0\0\0\x24alac", 17)?
    };
    (bits > 0).then_some(bits)
}

pub fn open_remote_decoder(reader: crate::data::streaming::RemoteReader) -> Result<MediaDecoder> {
    open_remote_decoder_with_map(reader).map(|(decoder, _)| decoder)
}

pub fn open_remote_decoder_with_map(
    reader: crate::data::streaming::RemoteReader,
) -> Result<(MediaDecoder, Option<SeekMap>)> {
    let len = reader.len();
    decoder_for(MediaReader::Remote(reader), len, true)
}

fn decoder_for(
    mut media: MediaReader,
    file_len: u64,
    coarse_seek: bool,
) -> Result<(MediaDecoder, Option<SeekMap>)> {
    let start = id3v2_len(&mut media, file_len)?;
    let (reader, map) = match flac_pieces(&mut media, start, file_len)? {
        Some((pieces, frames_start)) => {
            let reader = Spliced::new(media, pieces);
            let map = reader.map(frames_start);
            (reader, Some(map))
        }
        None => {
            let start = (start + empty_info_frame_len(&mut media, start)?).min(file_len);
            let pieces = vec![Piece::Source {
                from: start,
                len: file_len - start,
            }];
            (Spliced::new(media, pieces), None)
        }
    };
    let len = reader.len;
    let decoder = DecoderBuilder::new()
        .with_decoder::<OpusDecoder>()
        .with_data(reader)
        .with_byte_len(len)
        .with_coarse_seek(coarse_seek)
        .build()
        .context("decode")?;
    Ok((decoder, map))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::TextEncoding;
    use lofty::id3::v2::ExtendedTextFrame;

    #[test]
    fn the_bit_depth_is_read_from_the_header() {
        let mut wav = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(96_000u32.to_le_bytes());
        wav.extend(576_000u32.to_le_bytes());
        wav.extend(6u16.to_le_bytes());
        wav.extend(24u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(600u32.to_le_bytes());
        wav.extend([0u8; 600]);
        let size = u32::try_from(wav.len() - 8).unwrap();
        wav[4..8].copy_from_slice(&size.to_le_bytes());

        assert_eq!(header_bit_depth(&wav), Some(24));

        let mut flac = b"fLaC\0\0\0\x22".to_vec();
        flac.extend([0u8; 10]);
        flac.extend([0x0a, 0xc4, 0x42, 0xf0]);
        assert_eq!(header_bit_depth(&flac), Some(16));

        let mut alac = b"\0\0\0\x20ftypM4A \0\0\0\x24alac\0\0\0\0".to_vec();
        alac.extend([0, 0, 0x10, 0, 0, 24, 40, 10]);
        assert_eq!(header_bit_depth(&alac), Some(24));
        assert_eq!(header_bit_depth(&[0u8; 64]), None);
    }

    #[test]
    fn only_info_frames_without_a_frame_count_are_skipped() {
        let mut data = vec![0u8; 2048];
        data[..4].copy_from_slice(&[0xFF, 0xFB, 0xE0, 0x44]);
        data[36..40].copy_from_slice(b"Info");
        data[43] = 0x0F;
        let skipped = |data: &[u8]| empty_info_frame_len(&mut io::Cursor::new(data), 0).unwrap();
        assert_eq!(skipped(&data), 1044);
        data[47] = 1;
        assert_eq!(skipped(&data), 0);
        data[47] = 0;
        data[0] = 0;
        assert_eq!(skipped(&data), 0);
    }

    #[test]
    fn normalizes_omm_ids() {
        assert_eq!(
            normalize_omm_id(" 1024303286 ").as_deref(),
            Some("1024303286")
        );
        assert_eq!(normalize_omm_id("omm:song:1024303286"), None);
        assert_eq!(normalize_omm_id("0123"), None);
        assert_eq!(normalize_omm_id("12a"), None);
        assert_eq!(normalize_omm_id(""), None);
    }

    #[test]
    fn reads_omm_ids_from_id3_user_text() {
        let mut id3 = Id3v2Tag::new();
        for (name, value) in [
            ("OMM_SONG_ID", "1024303286"),
            ("OMM_ALBUM_ID", "1028859113"),
            ("OMM_ARTIST_ID", "1005090652"),
        ] {
            id3.insert(Frame::UserText(ExtendedTextFrame::new(
                TextEncoding::UTF8,
                name,
                value,
            )));
        }
        let tag = Tag::from(id3);
        let meta = extract_metadata_from_tag(Some(&tag), Duration::ZERO);
        assert_eq!(meta.omm_song_id.as_deref(), Some("1024303286"));
        assert_eq!(meta.omm_album_id.as_deref(), Some("1028859113"));
        assert_eq!(meta.omm_artist_id.as_deref(), Some("1005090652"));
    }

    #[test]
    fn reads_omm_ids_from_vorbis_comments() {
        let mut comments = VorbisComments::new();
        comments.push("omm_song_id".into(), "1024303286".into());
        comments.push("OMM_ARTIST_ID".into(), "1005090652".into());
        let tag = Tag::from(comments);
        let meta = extract_metadata_from_tag(Some(&tag), Duration::ZERO);
        assert_eq!(meta.omm_song_id.as_deref(), Some("1024303286"));
        assert_eq!(meta.omm_album_id, None);
        assert_eq!(meta.omm_artist_id.as_deref(), Some("1005090652"));
    }

    #[test]
    fn normalizes_isrc_and_upc() {
        assert_eq!(
            normalize_isrc("us-rc1-76-07839").as_deref(),
            Some("USRC17607839")
        );
        assert_eq!(normalize_isrc("not an isrc"), None);
        assert_eq!(
            normalize_upc("0602 5778 1234 5").as_deref(),
            Some("0602577812345")
        );
        assert_eq!(normalize_upc("0000000000000"), None);
        assert_eq!(normalize_upc("12"), None);
    }

    #[test]
    fn spliced_reads_and_seeks_relative_to_the_start() {
        let source = Piece::Source { from: 4, len: 6 };
        let mut view = Spliced::new(Cursor::new(b"0123456789".to_vec()), vec![source]);
        let mut buf = [0u8; 2];
        view.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"45");
        assert_eq!(view.seek(SeekFrom::Start(3)).unwrap(), 3);
        view.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"78");
        assert_eq!(view.seek(SeekFrom::End(0)).unwrap(), 6);
        assert_eq!(view.seek(SeekFrom::Current(-1)).unwrap(), 5);
    }

    fn flac_block(kind: u8, last: bool, body: &[u8]) -> Vec<u8> {
        let len = body.len();
        let mut block = vec![
            if last { 0x80 } else { 0 } | kind,
            (len >> 16) as u8,
            (len >> 8) as u8,
            len as u8,
        ];
        block.extend_from_slice(body);
        block
    }

    #[test]
    fn flac_pictures_are_left_out_of_the_decoded_view() {
        let mut file = b"fLaC".to_vec();
        file.extend(flac_block(FLAC_STREAMINFO, false, &[7; 34]));
        file.extend(flac_block(6, false, &[9; 5000]));
        file.extend(flac_block(FLAC_SEEKTABLE, false, &[5; 18]));
        file.extend(flac_block(4, true, &[1; 40]));
        file.extend_from_slice(b"FRAMES");
        let len = file.len() as u64;
        let mut cursor = Cursor::new(file);
        let (pieces, frames_start) = flac_pieces(&mut cursor, 0, len).unwrap().unwrap();
        let mut view = Spliced::new(cursor, pieces);
        let mut out = Vec::new();
        view.read_to_end(&mut out).unwrap();
        let mut expected = b"fLaC".to_vec();
        expected.extend(flac_block(FLAC_STREAMINFO, false, &[7; 34]));
        expected.extend(flac_block(FLAC_SEEKTABLE, true, &[5; 18]));
        let header_len = expected.len() as u64;
        expected.extend_from_slice(b"FRAMES");
        assert_eq!(out, expected);
        assert_eq!(frames_start, header_len);
        let map = view.map(frames_start);
        assert_eq!(map.source_of(frames_start), len - 6);
    }

    #[test]
    fn seek_probes_follow_the_estimate_and_end_in_a_window() {
        let map = SeekMap {
            spans: vec![Span {
                at: 0,
                source: Some(0),
                len: 64 * 1024 * 1024,
            }],
            frames_start: 0,
            len: 64 * 1024 * 1024,
        };
        let ranges = map.probe_ranges(0.25);
        assert_eq!(ranges[0].0, 32 * 1024 * 1024);
        assert_eq!(ranges[1].0, 16 * 1024 * 1024);
        let (from, to) = *ranges.last().unwrap();
        assert!(from <= 16 * 1024 * 1024 && to >= 16 * 1024 * 1024);
        assert!(to - from < 2 * 1024 * 1024);
    }

    #[test]
    fn reads_the_codec_and_bitrate_of_a_wav_file() {
        let path = std::env::temp_dir().join(format!("vleer_format_{}.bin", std::process::id()));
        let samples = vec![0u8; 44_100 * 4];
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + samples.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        for field in [16u32.to_le_bytes().to_vec(), vec![1, 0, 2, 0]] {
            wav.extend(field);
        }
        wav.extend_from_slice(&44_100u32.to_le_bytes());
        wav.extend_from_slice(&176_400u32.to_le_bytes());
        wav.extend_from_slice(&[4, 0, 16, 0]);
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(samples.len() as u32).to_le_bytes());
        wav.extend(samples);
        std::fs::write(&path, wav).unwrap();

        let format = read_audio_format(&path).unwrap();

        assert_eq!(format.codec, "wav");
        assert_eq!(format.bitrate, Some(1411));
        assert_eq!(read_track(&path).unwrap().0.format, Some(format));
        std::fs::remove_file(&path).unwrap();
    }
}
