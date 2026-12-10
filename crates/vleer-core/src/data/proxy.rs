use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

use crate::data::config::Config;
use crate::data::db::Database;
use crate::data::models::Cuid;
use crate::data::streaming;

pub struct StreamProxy {
    port: u16,
}

impl StreamProxy {
    pub fn start(db: Database, config: Config) -> Option<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).ok()?;
        let port = listener.local_addr().ok()?.port();
        std::thread::Builder::new()
            .name("stream-proxy".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let (db, config) = (db.clone(), config.clone());
                    std::thread::spawn(move || {
                        let _ = serve(stream, &db, &config);
                    });
                }
            })
            .ok()?;
        Some(Self { port })
    }

    pub fn url_for(&self, song_id: &str) -> String {
        format!("http://127.0.0.1:{}/stream/{song_id}", self.port)
    }
}

fn parse_range(value: &str) -> Option<(u64, u64)> {
    let spec = value.trim().strip_prefix("bytes=")?;
    let (start, end) = spec.split_once('-')?;
    let start = start.trim().parse::<u64>().ok()?;
    let end = match end.trim() {
        "" => u64::MAX,
        end => end.parse::<u64>().ok()?,
    };
    Some((start, end))
}

fn song_id(path: &str) -> Option<String> {
    let name = path.strip_prefix("/stream/")?;
    let id: String = name
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    (!id.is_empty()).then_some(id)
}

fn reply(out: &mut TcpStream, status: &str) -> std::io::Result<()> {
    write!(
        out,
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
}

fn serve(stream: TcpStream, db: &Database, config: &Config) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();
    let mut range = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? <= 2 {
            break;
        }
        let lower = header.to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("range:") {
            range = parse_range(value);
        }
    }
    let mut out = stream;
    out.set_read_timeout(None)?;
    let Some(id) = song_id(&path) else {
        return reply(&mut out, "404 Not Found");
    };
    if method != "GET" && method != "HEAD" {
        return reply(&mut out, "405 Method Not Allowed");
    }
    let head = method == "HEAD";
    let setting = config.get().servers.stream.clone();
    let ask = if head { Some((0, 0)) } else { range };
    let Ok(response) = streaming::open_proxy_stream(db, &Cuid::from(id), &setting, ask) else {
        return reply(&mut out, "502 Bad Gateway");
    };
    let content_type = if response.content_type.is_empty() {
        "audio/mpeg".to_string()
    } else {
        response.content_type.clone()
    };
    let total = response.total;
    let mut body = response.reader;

    if head {
        write!(
            out,
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
        )?;
        return Ok(());
    }

    let Some((from, to)) = range.filter(|_| total > 0) else {
        let length = if total > 0 {
            format!("Content-Length: {total}\r\n")
        } else {
            String::new()
        };
        write!(
            out,
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\n{length}Connection: close\r\n\r\n"
        )?;
        return pump(&mut body, &mut out, u64::MAX);
    };

    if !response.ranged {
        std::io::copy(&mut body.by_ref().take(from), &mut std::io::sink())?;
    }
    let start = if response.ranged { response.start } else { from };
    let end = to.min(total.saturating_sub(1));
    if start > end {
        return reply(&mut out, "416 Range Not Satisfiable");
    }
    let length = end - start + 1;
    write!(
        out,
        "HTTP/1.1 206 Partial Content\r\nContent-Type: {content_type}\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
    )?;
    pump(&mut body, &mut out, length)
}

fn pump(
    body: &mut Box<dyn Read + Send>,
    out: &mut TcpStream,
    limit: u64,
) -> std::io::Result<()> {
    let mut buffer = vec![0u8; 64 * 1024];
    let mut left = limit;
    while left > 0 {
        let want = buffer.len().min(left.min(usize::MAX as u64) as usize);
        let read = body.read(&mut buffer[..want])?;
        if read == 0 {
            break;
        }
        out.write_all(&buffer[..read])?;
        left -= read as u64;
    }
    out.flush()
}
