use crate::mp4::{self, Mp4Box};

pub struct Trun {
    pub sizes: Vec<u32>,
    pub durations: Vec<u32>,
}

pub fn parse_trun(b: &Mp4Box) -> Result<Trun, String> {
    let p = &b.payload;
    if p.len() < 8 {
        return Err("short trun".into());
    }
    let flags = u32::from_be_bytes([0, p[1], p[2], p[3]]);
    let count = u32::from_be_bytes(p[4..8].try_into().unwrap()) as usize;
    let mut pos = 8;
    if flags & 1 != 0 {
        pos += 4;
    }
    if flags & 4 != 0 {
        pos += 4;
    }
    let mut sizes = Vec::with_capacity(count);
    let mut durations = Vec::with_capacity(count);
    for _ in 0..count {
        if flags & 0x100 != 0 {
            if pos + 4 > p.len() {
                return Err("short trun entry".into());
            }
            durations.push(u32::from_be_bytes(p[pos..pos + 4].try_into().unwrap()));
            pos += 4;
        }
        if flags & 0x200 != 0 {
            if pos + 4 > p.len() {
                return Err("short trun entry".into());
            }
            sizes.push(u32::from_be_bytes(p[pos..pos + 4].try_into().unwrap()));
            pos += 4;
        } else {
            return Err("trun without per-sample sizes".into());
        }
        if flags & 0x400 != 0 {
            pos += 4;
        }
        if flags & 0x800 != 0 {
            pos += 4;
        }
    }
    Ok(Trun { sizes, durations })
}

pub fn split_segment(seg: &[u8]) -> Result<(Vec<Mp4Box>, Vec<Vec<u8>>), String> {
    let boxes = mp4::parse_boxes(seg)?;
    let mdat = mp4::find(&boxes, b"mdat").ok_or("no mdat")?.payload.clone();
    let moof_idx = boxes
        .iter()
        .position(|b| &b.typ == b"moof")
        .ok_or("no moof")?;
    let moof = boxes[moof_idx].clone();
    let mut samples = vec![];
    for traf in moof.children.iter().filter(|b| &b.typ == b"traf") {
        let trun = traf
            .children
            .iter()
            .find(|b| &b.typ == b"trun")
            .ok_or("no trun")?;
        let trun = parse_trun(trun)?;
        let mut off = 0usize;
        for s in &trun.sizes {
            let s = *s as usize;
            if off + s > mdat.len() {
                return Err("sample past mdat".into());
            }
            samples.push(mdat[off..off + s].to_vec());
            off += s;
        }
    }
    Ok((vec![moof], samples))
}

pub fn sample_ranges(seg: &[u8]) -> Result<Vec<(usize, usize)>, String> {
    let mut moof_at = None;
    let mut mdat_start = None;
    let mut i = 0;
    while i + 8 <= seg.len() {
        let size = u32::from_be_bytes(seg[i..i + 4].try_into().unwrap()) as usize;
        let typ: [u8; 4] = seg[i + 4..i + 8].try_into().unwrap();
        let (hdr, total) = if size == 1 {
            if i + 16 > seg.len() {
                return Err("bad largesize".into());
            }
            (
                16,
                u64::from_be_bytes(seg[i + 8..i + 16].try_into().unwrap()) as usize,
            )
        } else if size == 0 {
            (8, seg.len() - i)
        } else {
            (8, size)
        };
        if total < hdr || i + total > seg.len() {
            return Err(format!("bad box size {total}"));
        }
        if &typ == b"moof" {
            moof_at = Some((i, total));
        }
        if &typ == b"mdat" {
            mdat_start = Some(i + hdr);
            break;
        }
        i += total;
    }
    let (moof_at, moof_len) = moof_at.ok_or("no moof")?;
    let mdat_start = mdat_start.ok_or("no mdat")?;
    let parsed = mp4::parse_boxes(&seg[moof_at..moof_at + moof_len])?;
    let moof = parsed.first().ok_or("no moof")?;
    let mut ranges = vec![];
    let mut off = mdat_start;
    for traf in moof.children.iter().filter(|b| &b.typ == b"traf") {
        let trun = traf
            .children
            .iter()
            .find(|b| &b.typ == b"trun")
            .ok_or("no trun")?;
        for s in parse_trun(trun)?.sizes {
            ranges.push((off, s as usize));
            off += s as usize;
        }
    }
    Ok(ranges)
}

fn is_protect(b: &Mp4Box) -> bool {
    matches!(
        &b.typ,
        b"senc" | b"saiz" | b"saio" | b"sbgp" | b"sgpd" | b"pssh" | b"uuid" | b"tenc"
    )
}

fn clear_traf(traf: &mut Mp4Box) {
    traf.children.retain(|b| !is_protect(b));
}

fn patch_trun_offset(trun: &mut Mp4Box, moof_size: usize) {
    let p = &mut trun.payload;
    if p.len() < 12 {
        return;
    }
    let flags = u32::from_be_bytes([0, p[1], p[2], p[3]]);
    if flags & 1 == 0 {
        return;
    }
    let off = (moof_size + 8) as i32;
    p[8..12].copy_from_slice(&off.to_be_bytes());
}

pub fn rebuild_segment(
    moof_boxes: Vec<Mp4Box>,
    decrypted: Vec<Vec<u8>>,
) -> Result<Vec<u8>, String> {
    let mut moof = moof_boxes.into_iter().next().ok_or("no moof")?;
    let mut new_mdat = vec![];
    let mut di = 0;
    for traf in moof.children.iter_mut().filter(|b| &b.typ == b"traf") {
        let trun = traf
            .children
            .iter()
            .find(|b| &b.typ == b"trun")
            .ok_or("no trun")?;
        let sizes = parse_trun(trun)?.sizes;
        for s in sizes {
            if di >= decrypted.len() {
                return Err("sample count mismatch".into());
            }
            if decrypted[di].len() != s as usize {
                return Err("decrypted size mismatch".into());
            }
            new_mdat.extend_from_slice(&decrypted[di]);
            di += 1;
        }
        clear_traf(traf);
    }
    if di != decrypted.len() {
        return Err("sample count mismatch".into());
    }
    moof.children
        .retain(|b| &b.typ != b"pssh" && &b.typ != b"uuid");
    let moof_size = mp4::encode_boxes(std::slice::from_ref(&moof)).len();
    for traf in moof.children.iter_mut().filter(|b| &b.typ == b"traf") {
        if let Some(trun) = traf.children.iter_mut().find(|b| &b.typ == b"trun") {
            patch_trun_offset(trun, moof_size);
        }
    }
    let mut out = mp4::encode_boxes(std::slice::from_ref(&moof));
    out.extend_from_slice(&(new_mdat.len() as u32 + 8).to_be_bytes());
    out.extend_from_slice(b"mdat");
    out.extend_from_slice(&new_mdat);
    Ok(out)
}

pub fn split_init(data: &[u8]) -> Vec<Mp4Box> {
    let mut out = vec![];
    let mut i = 0;
    while i + 8 <= data.len() {
        let size = u32::from_be_bytes(data[i..i + 4].try_into().unwrap()) as usize;
        let typ: [u8; 4] = data[i + 4..i + 8].try_into().unwrap();
        if &typ == b"ftyp" || &typ == b"moov" || &typ == b"styp" {
            if size < 8 || i + size > data.len() {
                break;
            }
            match mp4::parse_boxes(&data[i..i + size]) {
                Ok(mut v) => out.append(&mut v),
                Err(_) => break,
            }
            i += size;
        } else {
            break;
        }
    }
    out
}

pub fn clear_init(init: &[u8]) -> Result<Vec<u8>, String> {
    let mut boxes = split_init(init);
    if boxes.is_empty() {
        return Err("no init boxes".into());
    }
    let mut changed = false;
    for b in boxes.iter_mut() {
        transform_init_box(b, &mut changed);
    }
    if !changed {
        return Err("no encrypted sample entry found".into());
    }
    strip_pssh(&mut boxes);
    Ok(mp4::encode_boxes(&boxes))
}

fn transform_init_box(b: &mut Mp4Box, changed: &mut bool) {
    if &b.typ == b"stsd" {
        for e in b.children.iter_mut() {
            if &e.typ == b"enca" {
                if e.payload.len() < 28 {
                    continue;
                }
                if let Ok(kids) = mp4::parse_boxes(&e.payload[28..]) {
                    let inner = kids
                        .iter()
                        .find(|k| matches!(&k.typ, b"alac" | b"mp4a" | b"ac-3" | b"ec-3"));
                    if let Some(inner) = inner {
                        let typ = inner.typ;
                        let mut payload = e.payload[..28].to_vec();
                        payload.extend_from_slice(&mp4::encode_boxes(std::slice::from_ref(inner)));
                        e.typ = typ;
                        e.payload = payload;
                        e.children.clear();
                        *changed = true;
                    }
                }
            }
        }
    }
    for c in b.children.iter_mut() {
        transform_init_box(c, changed);
    }
}

fn strip_pssh(boxes: &mut Vec<Mp4Box>) {
    boxes.retain(|b| &b.typ != b"pssh" && &b.typ != b"uuid");
    for b in boxes.iter_mut() {
        strip_pssh(&mut b.children);
        if &b.typ == b"stsd" {
            continue;
        }
    }
}

struct Entry {
    raw: Vec<u8>,
    frame_len: u32,
    alac: bool,
}

fn find_entry(init_clear: &[u8]) -> Result<Entry, String> {
    let boxes = mp4::parse_boxes(init_clear)?;
    let stsd = mp4::child_path(
        &boxes,
        &[*b"moov", *b"trak", *b"mdia", *b"minf", *b"stbl", *b"stsd"],
    )
    .ok_or("no stsd")?;
    let entry = stsd.children.first().ok_or("no entry")?;
    let alac = &entry.typ == b"alac";
    let entry_raw = mp4::encode_boxes(std::slice::from_ref(entry));
    let frame_len = if alac {
        let kids = mp4::parse_boxes(&entry_raw[8 + 28..]).unwrap_or_default();
        kids.iter()
            .find(|k| &k.typ == b"alac")
            .map(|k| alac_frame_length(&mp4::encode_boxes(std::slice::from_ref(k))))
            .unwrap_or(4096)
    } else {
        1024
    };
    Ok(Entry {
        raw: entry_raw,
        frame_len: frame_len.max(1),
        alac,
    })
}

fn alac_frame_length(alac_box: &[u8]) -> u32 {
    if alac_box.len() >= 8 + 28 + 4 {
        u32::from_be_bytes(alac_box[8 + 28..8 + 32].try_into().unwrap_or([0, 0, 16, 0]))
    } else {
        4096
    }
}

fn alac_params(entry_raw: &[u8]) -> (u32, u32, u32) {
    let cfg = 8 + 28 + 12;
    if entry_raw.len() >= cfg + 10 {
        let c = &entry_raw[cfg..];
        let fl = u32::from_be_bytes([c[0], c[1], c[2], c[3]]);
        (fl, c[5] as u32, c[9] as u32)
    } else {
        (4096, 16, 2)
    }
}

fn get_bit(b: &[u8], i: usize) -> bool {
    b[i / 8] >> (7 - i % 8) & 1 == 1
}

pub fn fix_escape_end(sample: &mut [u8], frame_len: u32, depth: u32, channels: u32) {
    if sample.len() < 4 || channels == 0 || channels > 2 {
        return;
    }
    let tag = sample[0] >> 5;
    if tag as u32 != channels - 1 {
        return;
    }
    let hb = (sample[2] >> 1) & 0xF;
    if hb & 0x1 == 0 || hb & 0x8 != 0 || hb & 0x6 != 0 {
        return;
    }
    let end = 23 + frame_len as usize * channels as usize * depth as usize;
    if end + 3 > sample.len() * 8 || (end + 3).div_ceil(8) != sample.len() {
        return;
    }
    if (0..3).all(|i| get_bit(sample, end + i)) {
        return;
    }
    for i in 0..3 {
        sample[(end + i) / 8] |= 1 << (7 - (end + i) % 8);
    }
}

pub fn defragment(init_clear: &[u8], segments: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    let entry = find_entry(init_clear)?;
    let (frame_len, depth, channels) = alac_params(&entry.raw);
    let mut sizes: Vec<u32> = vec![];
    let mut durations: Vec<u32> = vec![];
    let mut mdat_data = vec![];
    for seg in segments {
        let boxes = mp4::parse_boxes(seg)?;
        let mdat = mp4::find(&boxes, b"mdat").ok_or("no mdat")?;
        let moof = boxes.iter().find(|b| &b.typ == b"moof").ok_or("no moof")?;
        let mut off = 0usize;
        for traf in moof.children.iter().filter(|b| &b.typ == b"traf") {
            let trun = traf
                .children
                .iter()
                .find(|b| &b.typ == b"trun")
                .ok_or("no trun")?;
            let trun = parse_trun(trun)?;
            for (i, s) in trun.sizes.iter().enumerate() {
                let s = *s as usize;
                if off + s > mdat.payload.len() {
                    return Err("sample past mdat".into());
                }
                let start = mdat_data.len();
                mdat_data.extend_from_slice(&mdat.payload[off..off + s]);
                if entry.alac {
                    let fl = if frame_len == 0 {
                        entry.frame_len
                    } else {
                        frame_len
                    };
                    fix_escape_end(&mut mdat_data[start..], fl, depth, channels);
                }
                sizes.push(s as u32);
                durations.push(*trun.durations.get(i).unwrap_or(&entry.frame_len));
                off += s;
            }
        }
    }
    if sizes.is_empty() {
        return Err("no samples".into());
    }
    let mut out = flat_header(init_clear, &sizes, &durations)?;
    out.extend_from_slice(&(mdat_data.len() as u32 + 8).to_be_bytes());
    out.extend_from_slice(b"mdat");
    out.extend_from_slice(&mdat_data);
    Ok(out)
}

fn full_box(typ: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = (payload.len() as u32 + 12).to_be_bytes().to_vec();
    v.extend_from_slice(typ);
    v.extend_from_slice(&[0, 0, 0, 0]);
    v.extend_from_slice(payload);
    v
}

fn rd_be(p: &[u8], at: usize, n: usize) -> u64 {
    p[at..at + n].iter().fold(0u64, |a, b| (a << 8) | *b as u64)
}

fn wr_be(p: &mut [u8], at: usize, n: usize, v: u64) {
    for i in 0..n {
        p[at + i] = (v >> (8 * (n - 1 - i))) as u8;
    }
}

fn time_fields(p: &[u8]) -> Option<(usize, usize, usize)> {
    match p.first()? {
        0 if p.len() >= 20 => Some((12, 16, 4)),
        1 if p.len() >= 32 => Some((20, 24, 8)),
        _ => None,
    }
}

fn set_durations(moov: &mut Mp4Box, ticks: u64) {
    let Some(trak) = moov.children.iter_mut().find(|b| &b.typ == b"trak") else {
        return;
    };
    let mut mdhd_ts = 0u64;
    if let Some(mdhd) = trak
        .children
        .iter_mut()
        .find(|b| &b.typ == b"mdia")
        .and_then(|m| m.children.iter_mut().find(|b| &b.typ == b"mdhd"))
        && let Some((ts_at, dur_at, n)) = time_fields(&mdhd.payload)
    {
        mdhd_ts = rd_be(&mdhd.payload, ts_at, 4);
        wr_be(&mut mdhd.payload, dur_at, n, ticks);
    }
    let mut movie_ticks = ticks;
    if let Some(mvhd) = moov.children.iter_mut().find(|b| &b.typ == b"mvhd")
        && let Some((ts_at, dur_at, n)) = time_fields(&mvhd.payload)
    {
        let ts = rd_be(&mvhd.payload, ts_at, 4);
        if mdhd_ts > 0 {
            movie_ticks = (ticks as u128 * ts as u128 / mdhd_ts as u128) as u64;
        }
        wr_be(&mut mvhd.payload, dur_at, n, movie_ticks);
    }
    if let Some(trak) = moov.children.iter_mut().find(|b| &b.typ == b"trak")
        && let Some(tkhd) = trak.children.iter_mut().find(|b| &b.typ == b"tkhd")
    {
        let (dur_at, n) = match tkhd.payload.first() {
            Some(0) if tkhd.payload.len() >= 24 => (20, 4),
            Some(1) if tkhd.payload.len() >= 36 => (28, 8),
            _ => return,
        };
        wr_be(&mut tkhd.payload, dur_at, n, movie_ticks);
    }
}

fn stts_box(durations: &[u32]) -> Vec<u8> {
    let mut runs: Vec<(u32, u32)> = vec![];
    for &d in durations {
        match runs.last_mut() {
            Some((delta, count)) if *delta == d => *count += 1,
            _ => runs.push((d, 1)),
        }
    }
    let mut payload = (runs.len() as u32).to_be_bytes().to_vec();
    for (delta, count) in runs {
        payload.extend_from_slice(&count.to_be_bytes());
        payload.extend_from_slice(&delta.to_be_bytes());
    }
    full_box(b"stts", &payload)
}

fn flat_header(init_clear: &[u8], sizes: &[u32], durations: &[u32]) -> Result<Vec<u8>, String> {
    if sizes.is_empty() {
        return Err("no samples".into());
    }
    let entry = find_entry(init_clear)?;
    let init_boxes = mp4::parse_boxes(init_clear)?;
    let ftyp = init_boxes
        .iter()
        .find(|b| &b.typ == b"ftyp")
        .ok_or("no ftyp")?;
    let ftyp_raw = mp4::encode_boxes(std::slice::from_ref(ftyp));
    let moov = init_boxes
        .iter()
        .find(|b| &b.typ == b"moov")
        .ok_or("no moov")?
        .clone();

    let mut stsd_payload = vec![0, 0, 0, 0, 0, 0, 0, 1];
    stsd_payload.extend_from_slice(&entry.raw);
    let mut stbl = vec![];
    stbl.extend_from_slice(&{
        let mut v = (stsd_payload.len() as u32 + 8).to_be_bytes().to_vec();
        v.extend_from_slice(b"stsd");
        v.extend_from_slice(&stsd_payload);
        v
    });
    let mut stbl_inner = stbl;
    stbl_inner.extend_from_slice(&stts_box(durations));
    let mut stsc = 1u32.to_be_bytes().to_vec();
    stsc.extend_from_slice(&1u32.to_be_bytes());
    stsc.extend_from_slice(&(sizes.len() as u32).to_be_bytes());
    stsc.extend_from_slice(&1u32.to_be_bytes());
    stbl_inner.extend_from_slice(&full_box(b"stsc", &stsc));
    let mut stsz = 0u32.to_be_bytes().to_vec();
    stsz.extend_from_slice(&(sizes.len() as u32).to_be_bytes());
    for s in sizes {
        stsz.extend_from_slice(&s.to_be_bytes());
    }
    stbl_inner.extend_from_slice(&full_box(b"stsz", &stsz));
    let stco_placeholder = full_box(b"stco", &[1u32.to_be_bytes(), 0u32.to_be_bytes()].concat());
    stbl_inner.extend_from_slice(&stco_placeholder);

    let mut new_moov = moov;
    remove_mvex(&mut new_moov);
    replace_stbl(&mut new_moov, stbl_inner)?;
    for trak in new_moov.children.iter_mut().filter(|b| &b.typ == b"trak") {
        trak.children.retain(|b| &b.typ != b"edts");
    }
    let ticks: u64 = durations.iter().map(|d| *d as u64).sum();
    set_durations(&mut new_moov, ticks);

    let mut moov_raw = mp4::encode_boxes(&[new_moov]);
    let chunk_offset = ftyp_raw.len() as u32 + moov_raw.len() as u32 + 8;
    patch_stco(&mut moov_raw, chunk_offset)?;

    let mut out = ftyp_raw;
    out.extend_from_slice(&moov_raw);
    Ok(out)
}

fn remove_mvex(moov: &mut Mp4Box) {
    moov.children
        .retain(|b| &b.typ != b"mvex" && &b.typ != b"pssh" && &b.typ != b"uuid");
    for c in moov.children.iter_mut() {
        remove_mvex(c);
    }
}

fn replace_stbl(moov: &mut Mp4Box, stbl_inner: Vec<u8>) -> Result<(), String> {
    let path: [&[u8; 4]; 4] = [b"trak", b"mdia", b"minf", b"stbl"];
    let mut node = moov;
    for t in path {
        node = node
            .children
            .iter_mut()
            .find(|b| &b.typ == t)
            .ok_or("stbl path")?;
    }
    let mut stbl_raw = (stbl_inner.len() as u32 + 8).to_be_bytes().to_vec();
    stbl_raw.extend_from_slice(b"stbl");
    stbl_raw.extend_from_slice(&stbl_inner);
    let reparsed = mp4::parse_boxes(&stbl_raw)?;
    node.children = reparsed
        .into_iter()
        .next()
        .map(|b| b.children)
        .unwrap_or_default();
    Ok(())
}

fn patch_stco(moov_raw: &mut [u8], offset: u32) -> Result<(), String> {
    let pos = find_box_pos(moov_raw, b"stco").ok_or("no stco")?;
    moov_raw[pos + 16..pos + 20].copy_from_slice(&offset.to_be_bytes());
    Ok(())
}

fn find_box_pos(data: &[u8], want: &[u8; 4]) -> Option<usize> {
    find_box_pos_in(data, 0, data.len(), want)
}

fn find_box_pos_in(data: &[u8], start: usize, end: usize, want: &[u8; 4]) -> Option<usize> {
    let mut i = start;
    while i + 8 <= end {
        let sz = u32::from_be_bytes(data[i..i + 4].try_into().ok()?) as usize;
        if &data[i + 4..i + 8] == want {
            return Some(i);
        }
        if sz >= 8 && i + sz <= end {
            if let Some(p) = find_box_pos_in(data, i + 8, i + sz, want) {
                return Some(p);
            }
            i += sz;
        } else {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_end_marker_restored() {
        let fl = 4u32;
        let end = 23 + fl as usize * 2 * 24;
        let len = (end + 3).div_ceil(8);
        let mut s = vec![0u8; len];
        s[0] = 0x20;
        s[2] = 0x02;
        fix_escape_end(&mut s, fl, 24, 2);
        assert!((0..3).all(|i| get_bit(&s, end + i)));
        let mut c = s.clone();
        fix_escape_end(&mut c, fl, 24, 2);
        assert_eq!(c, s);
    }

    #[test]
    fn trun_parses() {
        let mut payload = vec![0, 0, 0x03, 0x01];
        payload.extend_from_slice(&2u32.to_be_bytes());
        payload.extend_from_slice(&100i32.to_be_bytes());
        payload.extend_from_slice(&1024u32.to_be_bytes());
        payload.extend_from_slice(&10u32.to_be_bytes());
        payload.extend_from_slice(&1024u32.to_be_bytes());
        payload.extend_from_slice(&20u32.to_be_bytes());
        let b = Mp4Box {
            typ: *b"trun",
            children: vec![],
            payload,
            uuid: None,
        };
        let trun = parse_trun(&b).unwrap();
        assert_eq!(trun.sizes, vec![10, 20]);
        assert_eq!(trun.durations, vec![1024, 1024]);
    }

    #[test]
    fn split_init_stops_at_media() {
        let mut raw = vec![];
        raw.extend_from_slice(&28u32.to_be_bytes());
        raw.extend_from_slice(b"ftyp");
        raw.extend_from_slice(&[0u8; 20]);
        raw.extend_from_slice(&100u32.to_be_bytes());
        raw.extend_from_slice(b"moov");
        raw.extend_from_slice(&[0u8; 92]);
        raw.extend_from_slice(&200u32.to_be_bytes());
        raw.extend_from_slice(b"moof");
        raw.extend_from_slice(&[0u8; 10]);
        let boxes = split_init(&raw);
        assert_eq!(boxes.len(), 2);
    }

    #[test]
    fn protect_dropped() {
        let mut traf = Mp4Box {
            typ: *b"traf",
            children: vec![
                Mp4Box {
                    typ: *b"trun",
                    children: vec![],
                    payload: vec![0; 8],
                    uuid: None,
                },
                Mp4Box {
                    typ: *b"senc",
                    children: vec![],
                    payload: vec![1],
                    uuid: None,
                },
            ],
            payload: vec![],
            uuid: None,
        };
        clear_traf(&mut traf);
        assert_eq!(traf.children.len(), 1);
    }
}
