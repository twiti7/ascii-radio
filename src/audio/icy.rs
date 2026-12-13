use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const MAX_LEGACY_HEADER_LINE_BYTES: usize = 8 * 1024;
const MAX_LEGACY_HEADER_LINES: usize = 128;

#[derive(Debug, Clone, Default)]
pub struct IcyHeaders {
    pub name: Option<String>,
    pub genre: Option<String>,
    pub bitrate_kbps: Option<u32>,
    pub metaint: Option<usize>,
    pub content_type: Option<String>,
}

pub struct IcyStream {
    pub reader: Box<dyn Read + Send>,
    pub headers: IcyHeaders,
    pub final_url: String,
}

/// Open a direct Icecast/Shoutcast/HTTP stream with `Icy-MetaData: 1`.
/// Uses `ureq` first (supporting HTTPS, redirects, and HTTP/1.1). If `ureq` fails on an
/// `http://` URL (for example legacy Shoutcast v1 servers returning `ICY 200 OK`), falls
/// back to a lightweight raw `TcpStream` HTTP/1.0 reader.
pub fn open_icy_stream(
    agent: &ureq::Agent,
    url: &str,
    cancel: &AtomicBool,
) -> Result<IcyStream, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".to_string());
    }

    match agent
        .get(url)
        .set("User-Agent", "AsciiRadio/1.0")
        .set("Icy-MetaData", "1")
        .set("Accept", "*/*")
        .call()
    {
        Ok(resp) => {
            let final_url = resp.get_url().to_string();
            let headers = IcyHeaders {
                name: resp
                    .header("icy-name")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                genre: resp
                    .header("icy-genre")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                bitrate_kbps: resp
                    .header("icy-br")
                    .and_then(|s| s.trim().parse::<u32>().ok()),
                metaint: resp
                    .header("icy-metaint")
                    .and_then(|s| s.trim().parse::<usize>().ok())
                    .filter(|&m| m > 0),
                content_type: resp
                    .header("content-type")
                    .map(|s| s.split(';').next().unwrap_or(s).trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty()),
            };
            Ok(IcyStream {
                reader: Box::new(resp.into_reader()),
                headers,
                final_url,
            })
        }
        Err(ureq_err) => {
            if url.starts_with("http://") {
                open_legacy_shoutcast_v1(url).map_err(|legacy_err| {
                    format!("HTTP connect error ({ureq_err}); Shoutcast v1 fallback failed ({legacy_err})")
                })
            } else {
                Err(format!("HTTP connect error: {ureq_err}"))
            }
        }
    }
}

fn read_line_bounded<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, String> {
    let mut line = Vec::with_capacity(128);
    loop {
        let available = match reader.fill_buf() {
            Ok(buf) => buf,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("Failed reading header: {e}")),
        };
        if available.is_empty() {
            if line.is_empty() {
                return Ok(None);
            }
            return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
        }
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            let take = nl_pos + 1;
            if line.len() + take > max_bytes {
                return Err("HTTP header line too long".to_string());
            }
            line.extend_from_slice(&available[..take]);
            reader.consume(take);
            return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
        }
        let len = available.len();
        if line.len() + len > max_bytes {
            return Err("HTTP header line too long".to_string());
        }
        line.extend_from_slice(available);
        reader.consume(len);
    }
}

fn open_legacy_shoutcast_v1(url: &str) -> Result<IcyStream, String> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| "Shoutcast v1 fallback only supports http://".to_string())?;
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if host_port.contains(['\r', '\n', '\0']) || path.contains(['\r', '\n', '\0']) {
        return Err("Invalid control characters in stream URL".to_string());
    }
    let (host, port) = if let Some((h, p)) = host_port.rsplit_once(':') {
        (h, p.parse::<u16>().unwrap_or(80))
    } else {
        (host_port, 80)
    };

    let addrs = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolve for {host}:{port} failed: {e}"))?;
    let mut last_err: Option<io::Error> = None;
    let mut stream_opt: Option<TcpStream> = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(8)) {
            Ok(s) => {
                stream_opt = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let mut stream = stream_opt.ok_or_else(|| match last_err {
        Some(e) => format!("TCP connect to {host}:{port} failed: {e}"),
        None => format!("TCP connect to {host}:{port} failed: no addresses resolved"),
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(12)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(8)));

    let req = format!(
        "GET {path} HTTP/1.0\r\nHost: {host_port}\r\nUser-Agent: AsciiRadio/1.0\r\nIcy-MetaData: 1\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("Failed writing request: {e}"))?;

    let mut reader = BufReader::new(stream);
    let status_line = read_line_bounded(&mut reader, MAX_LEGACY_HEADER_LINE_BYTES)?
        .ok_or_else(|| "Unexpected EOF reading status line".to_string())?;

    let upper = status_line.to_ascii_uppercase();
    if !(upper.starts_with("ICY 200") || (upper.starts_with("HTTP/") && upper.contains(" 200"))) {
        return Err(format!("Unexpected status: {}", status_line.trim()));
    }

    let mut headers = IcyHeaders::default();
    let mut header_count = 0usize;
    while let Some(line) = read_line_bounded(&mut reader, MAX_LEGACY_HEADER_LINE_BYTES)? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > MAX_LEGACY_HEADER_LINES {
            return Err("Too many HTTP response headers".to_string());
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            match key.as_str() {
                "icy-name" if !val.is_empty() => headers.name = Some(val.to_string()),
                "icy-genre" if !val.is_empty() => headers.genre = Some(val.to_string()),
                "icy-br" => headers.bitrate_kbps = val.parse::<u32>().ok(),
                "icy-metaint" => headers.metaint = val.parse::<usize>().ok().filter(|&m| m > 0),
                "content-type" if !val.is_empty() => {
                    headers.content_type = Some(
                        val.split(';')
                            .next()
                            .unwrap_or(val)
                            .trim()
                            .to_ascii_lowercase(),
                    )
                }
                _ => {}
            }
        }
    }

    Ok(IcyStream {
        reader: Box::new(reader),
        headers,
        final_url: url.to_string(),
    })
}

/// Wraps a stream `R`, stripping in-band Shoutcast/Icecast ICY metadata every `metaint` bytes
/// and notifying via callback whenever `StreamTitle` changes.
pub struct IcyDemuxReader<R: Read, F: FnMut(String)> {
    inner: R,
    metaint: Option<usize>,
    until_meta: usize,
    cancel: Arc<AtomicBool>,
    on_title: F,
    last_title: String,
    bytes_counter: Option<Arc<std::sync::atomic::AtomicU64>>,
}

impl<R: Read, F: FnMut(String)> IcyDemuxReader<R, F> {
    pub fn new(
        inner: R,
        metaint: Option<usize>,
        cancel: Arc<AtomicBool>,
        bytes_counter: Option<Arc<std::sync::atomic::AtomicU64>>,
        on_title: F,
    ) -> Self {
        Self {
            inner,
            metaint,
            until_meta: metaint.unwrap_or(0),
            cancel,
            on_title,
            last_title: String::new(),
            bytes_counter,
        }
    }

    /// Returns `Ok(true)` if a metadata block was read, or `Ok(false)` on clean EOF at boundary.
    fn read_icy_metadata_block(&mut self) -> io::Result<bool> {
        let mut len_byte = [0u8; 1];
        loop {
            match self.inner.read(&mut len_byte) {
                Ok(0) => return Ok(false),
                Ok(1) => break,
                Ok(_) => unreachable!(),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        let meta_len = (len_byte[0] as usize) * 16;
        if meta_len == 0 {
            return Ok(true);
        }
        let mut meta_buf = vec![0u8; meta_len];
        self.inner.read_exact(&mut meta_buf)?;
        if let Some(title) = parse_icy_stream_title(&meta_buf) {
            if title != self.last_title {
                self.last_title = title.clone();
                (self.on_title)(title);
            }
        }
        Ok(true)
    }
}

impl<R: Read, F: FnMut(String)> Read for IcyDemuxReader<R, F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Stream cancelled",
            ));
        }
        if buf.is_empty() {
            return Ok(0);
        }

        let n = if let Some(metaint) = self.metaint {
            if self.until_meta == 0 {
                if !self.read_icy_metadata_block()? {
                    return Ok(0);
                }
                self.until_meta = metaint;
            }
            let max_read = buf.len().min(self.until_meta);
            let read_n = self.inner.read(&mut buf[..max_read])?;
            self.until_meta -= read_n;
            read_n
        } else {
            self.inner.read(buf)?
        };

        if n > 0 {
            if let Some(counter) = &self.bytes_counter {
                counter.fetch_add(n as u64, Ordering::Relaxed);
            }
        }

        Ok(n)
    }
}

pub fn parse_icy_stream_title(raw: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(raw);
    let trimmed = text.trim_end_matches('\0');
    let key = "StreamTitle='";
    let start = trimmed.find(key)? + key.len();
    let rest = &trimmed[start..];

    // ICY normally terminates with "';" (or end quote before ';StreamUrl=')
    let end = rest
        .find("';")
        .or_else(|| rest.rfind('\''))
        .unwrap_or(rest.len());
    let title = rest[..end].trim();
    if title.is_empty() {
        None
    } else {
        Some(title.to_string())
    }
}
