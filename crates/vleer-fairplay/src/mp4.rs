use std::collections::HashSet;

#[derive(Debug, Clone)]
pub struct Mp4Box {
    pub typ: [u8; 4],
    pub children: Vec<Mp4Box>,
    pub payload: Vec<u8>,
    pub uuid: Option<[u8; 16]>,
}

fn containers() -> HashSet<[u8; 4]> {
    [
        b"moov", b"trak", b"mdia", b"minf", b"stbl", b"mvex", b"moof", b"traf", b"sinf", b"schi",
        b"edts", b"mfra", b"udta", b"strk",
    ]
    .iter()
    .map(|b| **b)
    .collect()
}

pub fn parse_boxes(data: &[u8]) -> Result<Vec<Mp4Box>, String> {
    parse_range(data, 0, data.len())
}

fn parse_range(data: &[u8], start: usize, end: usize) -> Result<Vec<Mp4Box>, String> {
    let mut out = vec![];
    let mut i = start;
    while i + 8 <= end {
        let size = u32::from_be_bytes(data[i..i + 4].try_into().unwrap()) as usize;
        let typ: [u8; 4] = data[i + 4..i + 8].try_into().unwrap();
        let (hdr, total) = if size == 1 {
            if i + 16 > end {
                return Err("bad largesize".into());
            }
            (
                16,
                u64::from_be_bytes(data[i + 8..i + 16].try_into().unwrap()) as usize,
            )
        } else if size == 0 {
            (8, end - i)
        } else {
            (8, size)
        };
        if total < hdr || i + total > end {
            return Err(format!("bad box size {total}"));
        }
        let (uuid, body_start) = if &typ == b"uuid" {
            if i + hdr + 16 > end {
                return Err("bad uuid".into());
            }
            let mut u = [0u8; 16];
            u.copy_from_slice(&data[i + hdr..i + hdr + 16]);
            (Some(u), i + hdr + 16)
        } else {
            (None, i + hdr)
        };
        let body_end = i + total;
        let (children, payload) = if containers().contains(&typ) && body_start < body_end {
            (parse_range(data, body_start, body_end)?, vec![])
        } else {
            (vec![], data[body_start..body_end].to_vec())
        };
        if typ == *b"stsd" {
            let inner = parse_stsd_entries(&payload)?;
            out.push(Mp4Box {
                typ,
                children: inner,
                payload: vec![],
                uuid,
            });
        } else {
            out.push(Mp4Box {
                typ,
                children,
                payload,
                uuid,
            });
        }
        if total == 0 {
            break;
        }
        i += total;
    }
    Ok(out)
}

fn parse_stsd_entries(payload: &[u8]) -> Result<Vec<Mp4Box>, String> {
    if payload.len() < 8 {
        return Err("short stsd".into());
    }
    parse_range(payload, 8, payload.len())
}

pub fn encode_boxes(boxes: &[Mp4Box]) -> Vec<u8> {
    let mut out = vec![];
    for b in boxes {
        encode_box(b, &mut out);
    }
    out
}

fn encode_box(b: &Mp4Box, out: &mut Vec<u8>) {
    let mut body = vec![];
    if b.typ == *b"stsd" {
        body.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
        for c in &b.children {
            encode_box(c, &mut body);
        }
    } else if !b.children.is_empty() {
        for c in &b.children {
            encode_box(c, &mut body);
        }
    } else {
        body.extend_from_slice(&b.payload);
    }
    let mut hdr = vec![];
    if b.typ == *b"uuid" {
        hdr.extend_from_slice(&(body.len() as u32 + 24).to_be_bytes());
        hdr.extend_from_slice(b"uuid");
        hdr.extend_from_slice(&b.uuid.unwrap_or([0u8; 16]));
    } else {
        hdr.extend_from_slice(&(body.len() as u32 + 8).to_be_bytes());
        hdr.extend_from_slice(&b.typ);
    }
    out.extend_from_slice(&hdr);
    out.extend_from_slice(&body);
}

pub fn find<'a>(boxes: &'a [Mp4Box], typ: &[u8; 4]) -> Option<&'a Mp4Box> {
    boxes.iter().find(|b| &b.typ == typ)
}

pub fn child_path<'a>(boxes: &'a [Mp4Box], path: &[[u8; 4]]) -> Option<&'a Mp4Box> {
    let mut cur = boxes;
    let mut node = None;
    for t in path {
        node = find(cur, t);
        cur = &node?.children;
    }
    node
}

#[cfg(test)]
mod tests {
    use super::*;

    fn box_bytes(typ: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut v = (payload.len() as u32 + 8).to_be_bytes().to_vec();
        v.extend_from_slice(typ);
        v.extend_from_slice(payload);
        v
    }

    #[test]
    fn roundtrip_nested() {
        let mut inner = box_bytes(b"mvhd", &[1, 2, 3, 4]);
        inner.extend(box_bytes(b"trak", &box_bytes(b"tkhd", &[9])));
        let raw = box_bytes(b"moov", &inner);
        let boxes = parse_boxes(&raw).unwrap();
        assert_eq!(boxes.len(), 1);
        assert_eq!(boxes[0].children.len(), 2);
        assert_eq!(encode_boxes(&boxes), raw);
    }

    #[test]
    fn stsd_entries_split() {
        let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stsd.extend(box_bytes(b"mp4a", &[7, 7, 7]));
        let raw = box_bytes(b"stsd", &stsd);
        let boxes = parse_boxes(&raw).unwrap();
        assert_eq!(boxes[0].children.len(), 1);
        assert_eq!(boxes[0].children[0].typ, *b"mp4a");
        assert_eq!(encode_boxes(&boxes), raw);
    }

    #[test]
    fn rejects_truncated() {
        assert!(parse_boxes(&[0, 0, 0, 20, b'm', b'o', b'o', b'v']).is_err());
        assert!(parse_boxes(&[0, 0, 0]).unwrap().is_empty());
    }
}
